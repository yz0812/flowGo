"""Build offline flowGo package envelopes and a static catalog. No network I/O."""

import argparse
import getpass
import hashlib
import html
import json
import os
from pathlib import Path
import re
import time
import unicodedata
from datetime import datetime, timezone

from cryptography.exceptions import InvalidSignature, UnsupportedAlgorithm
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import padding, rsa


LIMIT = 256 * 1024
PREFIX = {
    "payload": b"flowGo.windows.extension.v1\0",
    "catalog": b"flowGo.windows.catalog.v1\0",
}
PSS = padding.PSS(mgf=padding.MGF1(hashes.SHA256()), salt_length=32)
CATEGORIES = {
    "uppercase": "文本转换", "lowercase": "文本转换", "trim": "文本转换",
    "preview": "文件预览", "web": "网页查询", "theme": "主题",
    "icons": "图标包", "workflow": "工作流模板",
}


def require(condition, error):
    if not condition:
        raise ValueError(error)


def read(path):
    with path.open("rb") as f:
        data = f.read(LIMIT + 1)
    require(0 < len(data) <= LIMIT, "输入文件为空或超过 256 KiB")
    return data


def write(path, data):
    with path.open("xb") as f:
        f.write(data)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "JSON 出现重复字段")
        result[key] = value
    return result


def parse(data):
    def invalid(_):
        raise ValueError("JSON 数字无效")
    doc = json.loads(data, object_pairs_hook=unique, parse_constant=invalid)
    require(isinstance(doc, dict), "需要 JSON 对象")
    return doc


def encode(doc):
    result = json.dumps(doc, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()
    require(len(result) <= LIMIT, "签名文件超过 256 KiB，请缩小目录或包")
    return result


def key_bytes(key):
    require(isinstance(key, rsa.RSAPrivateKey) and key.key_size == 3072, "需要 RSA-3072 私钥")
    public = key.public_key().public_numbers()
    require(public.e == 65537, "公钥指数必须为 65537")
    return public.n.to_bytes(384, "big")


def passphrase():
    require(os.isatty(0), "请在终端中交互输入私钥口令")
    value = getpass.getpass("私钥口令 ").encode()
    require(value, "请输入非空口令")
    return value


def create_key(path):
    password = passphrase()
    require(password == getpass.getpass("再次输入口令 ").encode(), "两次口令不一致")
    key = rsa.generate_private_key(public_exponent=65537, key_size=3072)
    protected = key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                  serialization.BestAvailableEncryption(password))
    with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, "O_BINARY", 0), 0o600), "wb") as f:
        f.write(protected)
    return key


def sign(key, kind, payload):
    sig = key.sign(PREFIX[kind] + payload, PSS, hashes.SHA256())
    return {kind: payload.decode(), "modulus": key_bytes(key).hex(), "signature": sig.hex()}


def verify(doc, kind):
    require(set(doc) == {kind, "modulus", "signature"}, "签名封装字段无效")
    for name in ("modulus", "signature"):
        require(re.fullmatch("[0-9a-fA-F]{768}", doc[name]), "签名或模数格式无效")
    modulus = bytes.fromhex(doc["modulus"])
    number = int.from_bytes(modulus, "big")
    require(number.bit_length() == 3072 and number % 2, "模数无效")
    pub = rsa.RSAPublicNumbers(65537, number).public_key()
    pub.verify(bytes.fromhex(doc["signature"]), PREFIX[kind] + doc[kind].encode(), PSS, hashes.SHA256())
    return hashlib.sha256(modulus).hexdigest(), parse(doc[kind])


def label(s):
    return (isinstance(s, str) and s == s.strip() and 0 < len(s.encode()) <= 96
            and not any(unicodedata.category(ch) == "Cc" or
                        ch in "\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069" for ch in s))


def valid_id(value):
    return isinstance(value, str) and re.fullmatch("[a-z0-9_.-]{1,96}", value)


def integer(value, bits):
    return type(value) is int and 0 < value < 2 ** bits


def check_package(p):
    require(set(p) == {"api", "name", "id", "author", "version", "keyword", "action"}
            and integer(p["api"], 8) and p["api"] == 1 and valid_id(p["id"])
            and valid_id(p["keyword"]) and label(p["name"]) and label(p["author"])
            and integer(p["version"], 32) and isinstance(p["action"], dict)
            and p["action"].get("type") in CATEGORIES, "扩展清单不满足 API 1 基本格式")


def check_policy(p):
    require(set(p) == {"name", "revision", "expires", "revoked_publishers", "withdrawn"}
            and label(p["name"]) and integer(p["revision"], 64) and integer(p["expires"], 63)
            and p["expires"] > time.time(), "目录字段、版本或有效期无效")
    revoked, withdrawn = p["revoked_publishers"], p["withdrawn"]
    require(isinstance(revoked, list) and len(revoked) <= 128
            and isinstance(withdrawn, list) and len(withdrawn) <= 512, "吊销记录格式无效或数量超限")
    for fingerprint in revoked:
        require(re.fullmatch("[0-9a-f]{64}", fingerprint), "吊销指纹需要小写 64 位十六进制")
    for item in withdrawn:
        require(isinstance(item, dict) and set(item) == {"publisher", "id", "version"}
                and re.fullmatch("[0-9a-f]{64}", item["publisher"])
                and valid_id(item["id"]) and integer(item["version"], 32), "下架记录无效")


def make_site(key, policy, packages, previous, output):
    check_policy(policy)
    if previous:
        signer, old = verify(parse(read(previous)), "catalog")
        require(signer == hashlib.sha256(key_bytes(key)).hexdigest(), "旧目录签名密钥与当前密钥不符")
        require(policy["revision"] > old["revision"], "目录版本必须递增")
        for field in ("revoked_publishers", "withdrawn"):
            require(all(v in policy[field] for v in old[field]), "不能省略旧目录的吊销或下架记录")
    require(len(packages) <= 128, "每份目录最多 128 个包")
    entries, cards, seen, authors = [], [], set(), {}
    for path in packages:
        entry = parse(read(path))
        pub, p = verify(entry, "payload")
        check_package(p)
        pair = (p["id"], p["version"])
        require(pair not in seen and authors.setdefault(p["id"], pub) == pub, "存在重复版本或同 ID 多个发布者")
        seen.add(pair)
        release = {"publisher": pub, "id": p["id"], "version": p["version"]}
        require(pub not in policy["revoked_publishers"] and release not in policy["withdrawn"], "目录包含已吊销或下架的包")
        entries.append(entry)
        cards.append((p, pub))
    catalog = encode(sign(key, "catalog", encode(dict(api=1, **policy, packages=entries))))
    page = landing_page(policy, cards)
    output.mkdir(parents=True, exist_ok=False)
    write(output / "catalog.json", catalog)
    write(output / "index.html", page)


def landing_page(policy, cards):
    escape = html.escape
    listing = []
    for p, pub in cards:
        listing.append(
            f'<article><span>{CATEGORIES[p["action"]["type"]]} · v{p["version"]}</span>'
            f'<h2>{escape(p["name"])}</h2><p>{escape(p["author"])}</p>'
            f'<code>{escape(p["id"])}</code>'
            f'<details><summary>发布者指纹</summary><code>{pub}</code></details></article>'
        )
    expiry = datetime.fromtimestamp(policy["expires"], timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    template = Path(__file__).with_name("market.html").read_text(encoding="utf-8")
    return template.format(name=escape(policy["name"]), revision=policy["revision"], expires=expiry,
                           count=len(cards), cards="\n".join(listing) or "<p>当前仅发布吊销记录。</p>",
                           revoked=len(policy["revoked_publishers"]), withdrawn=len(policy["withdrawn"])).encode()


def main():
    cli = argparse.ArgumentParser(description="离线生成 flowGo 签名包与静态扩展市场")
    commands = cli.add_subparsers(dest="command", required=True)
    create = commands.add_parser("new-key", help="创建加密私钥")
    create.add_argument("key", type=Path)
    package = commands.add_parser("package", help="签署单个声明式扩展")
    package.add_argument("key", type=Path)
    package.add_argument("manifest", type=Path)
    package.add_argument("output", type=Path)
    site = commands.add_parser("site", help="在新目录生成静态市场")
    site.add_argument("key", type=Path)
    site.add_argument("policy", type=Path)
    site.add_argument("output", type=Path)
    site.add_argument("packages", nargs="*", type=Path)
    site.add_argument("--previous", type=Path, help="上一版签名目录")
    args = cli.parse_args()
    if args.command == "new-key":
        key = create_key(args.key)
    else:
        key = serialization.load_pem_private_key(read(args.key), password=passphrase())
        key_bytes(key)
        if args.command == "package":
            raw = read(args.manifest)
            check_package(parse(raw.decode("utf-8")))
            write(args.output, encode(sign(key, "payload", raw)))
        else:
            make_site(key, parse(read(args.policy)), args.packages, args.previous, args.output)
    print("公钥指纹", hashlib.sha256(key_bytes(key)).hexdigest())


if __name__ == "__main__":
    try:
        main()
    except InvalidSignature:
        raise SystemExit("签名校验失败，未生成目录。")
    except (ValueError, OSError, EOFError, TypeError, KeyError, RecursionError,
            OverflowError, UnsupportedAlgorithm, AttributeError) as exc:
        raise SystemExit(f"生成失败，请检查口令、文件和字段。{exc}")
