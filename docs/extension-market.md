# 发布 flowGo 静态扩展市场

> 扩展中心已随效率中心移除，本文仅作历史参考。新的插件机制见[插件说明](plugins.md)。

维护者可以在离线电脑上生成两个静态文件。用户在「扩展中心」读取 `catalog.json`，浏览器可打开同目录的 `index.html`。仓库不包含生产密钥，应用也不会默认连接任何市场。可先查看[示例市场](validation/m4-m5/market/index.html)和[分版本人工核查步骤](validation/m4-m5/README.md#t31-签名目录与吊销)。

## 准备

使用 Python 3.10 或更新版本和 Python 包 `cryptography`。样例制作用的是 50.0.2。发布脚本为 [market.py](../scripts/market.py)，同目录需保留 [HTML 模板](../scripts/market.html)。下面的 PowerShell 命令从仓库根目录运行，使用当前用户的非公开工作目录。私钥文件和口令应由对应角色独立保管。示例把两个角色的步骤并列展示，实际分发时扩展作者只需交付签名包。

```powershell
$work = Join-Path $HOME 'flowgo-market-work'
New-Item -ItemType Directory -Path $work
python scripts/market.py new-key "$work/publisher.pem"
python scripts/market.py new-key "$work/catalog.pem"
```

两次都在终端交互输入口令，各会打印一个公钥指纹。通过独立于站点的渠道向使用者提供正确的目录和发布者指纹。密钥生成和签名使用 [cryptography 的 RSA 接口](https://cryptography.io/en/latest/hazmat/primitives/asymmetric/rsa/)，私钥按 [PKCS#8 加密序列化](https://cryptography.io/en/latest/hazmat/primitives/asymmetric/serialization/)。新建文件和输出目录均拒绝覆盖已有路径。

## 签署扩展并生成首版

先检查声明式包的 ID、版本、关键词及操作。以下演示签署[大写转换](validation/m4-m5/upper.json)。已有签名包的目录维护者可以直接使用作者交付的文件。

```powershell
python scripts/market.py package "$work/publisher.pem" docs/validation/m4-m5/upper.json "$work/upper-v1.json"
```

把以下策略保存为工作目录中的 `policy.json`，使用无 BOM 的 UTF-8。将 `name` 换成目录名称，`expires` 换成所需的 UTC Unix 秒数。下面的示例到 2031 年 1 月 1 日到期。

```json
{
  "name": "团队扩展",
  "revision": 1,
  "expires": 1924992000,
  "revoked_publishers": [],
  "withdrawn": []
}
```

```powershell
python scripts/market.py site "$work/catalog.pem" "$work/policy.json" "$work/site-r1" "$work/upper-v1.json"
```

每个包文件占一个命令行参数。目录可以只包含吊销记录。工具检查包签名、基本字段和重复版本，桌面端还会检查声明式动作、兼容性、别名冲突、权限和绑定密钥。

**只向 HTTPS 静态站点提供输出目录中的 `index.html` 和 `catalog.json`。** 网页与目录文件放在同一路径下，保证客户端可直接读取 JSON，无需跳转、登录或携带凭据。建议目录文件使用 `application/json` 和需重新验证的缓存策略。客户端禁止跟随重定向，下载总时限为 12 秒。站点不需要运行 Python、接收上传或访问私钥。

使用者在「扩展中心」输入 `https://站点地址/目录/catalog.json`，点击「连接上述地址 · 获取目录和更新」。也可把目录文件复制到本机，选择「读取本机目录文件」。首次信任后可单独保存不含查询参数的公开 HTTPS 地址，用于手动检查更新。路径中请勿放置令牌。目录地址不会自动轮询。

## 更新、下架和吊销

1. 用同一目录密钥生成新版，递增 `revision`，更新到期时间。每次修订都要带上仍提供的全部包和历史吊销记录。相同修订号只能重复分发同一份目录正文。
2. 下架特定版本时，从发布列表移除该包，在 `withdrawn` 内追加一项，字段为 `publisher`、`id`、`version`。其中 `publisher` 是该扩展发布者的小写 64 位十六进制指纹。仅移除列表项不会停用本地已安装的版本。
3. 吊销发布者时，把发布者指纹加入 `revoked_publishers`，移除该密钥签署的全部包。两类记录都要保留。可用以下命令构建仅发布吊销记录的第二版，先将修订后的策略保存到 `policy-r2.json`。

```powershell
python scripts/market.py site "$work/catalog.pem" "$work/policy-r2.json" "$work/site-r2" --previous "$work/site-r1/catalog.json"
```

`--previous` 会检查上一版签名、目录密钥、版本递增和历史记录。客户端也会以本机已经批准的版本为准执行检查。发布错误时使用更高修订号修正。每个目录密钥有独立版本链，同一密钥不宜维护不同市场。

4. 用户取得新目录并批准后，本机所有来源的匹配签名包都会停用，安装、启用、回退和文件预览也会受限。已复制到工作空间的独立草稿、已应用外观、已发出的网页请求不会被追溯撤销。对旧式未签名包无法按发布者指纹匹配。
5. 网络失败、目录过期和应用重启不会清除已批准记录。删除地址保留信任。只有确认移除目录信任才会删除该密钥的版本和吊销记录。其他目录的限制继续生效，已停用扩展需要手动启用。目录不支持自动换钥。

## 格式与限额

外层恰好包含三个字符串字段 `catalog`、`modulus`、`signature`。目录签名覆盖 ASCII 前缀 `flowGo.windows.catalog.v1`、单个零字节以及 `catalog` 字符串解码后的原始 UTF-8 字节。内层为 API 1，除策略的五个字段外还包含 `api` 和 `packages`。后者是独立签名的[扩展封装](validation/m4-m5/README.md#t31-发布者绑定)数组。目录和扩展签名均使用 RSA-3072、指数 65537、PSS、MGF1/SHA-256、SHA-256 和 32 字节盐，签名前缀不同。

目录最多 256 KiB、128 个包、128 个吊销指纹、512 条按版本下架记录。同一 ID 的不同版本须由同一发布者签署。旧式数组目录仍可用，但不能提交吊销记录，也不能替换已保存地址的签名目录。
