# Rebuild Inter-flowgo.ttf (Latin, opsz pinned to 14, weights 400-700):
#   curl -L -o Inter.ttf "https://github.com/google/fonts/raw/main/ofl/inter/Inter%5Bopsz,wght%5D.ttf"
#   python -m fontTools.varLib.instancer Inter.ttf wght=400:700 opsz=14 --update-name-table -o inter-inst.ttf
#   python -m fontTools.subset inter-inst.ttf --unicodes="U+0020-007E,U+00A0-024F,U+2000-206F,U+20A0-20CF,U+2100-215F,U+2190-21FF,U+2212,U+2215,U+FB01-FB02" --layout-features='*' --name-IDs='*' --name-legacy --output-file=Inter-flowgo.ttf
#
# Rebuild NotoSansSC-flowgo.ttf (needs `pip install fonttools`):
#   curl -L -o NotoSansSC.ttf "https://github.com/google/fonts/raw/main/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf"
#   python subset_chars.py   # writes chars.txt: GB2312 + Han used in crates/ + Latin/punctuation
#   python -m fontTools.varLib.instancer NotoSansSC.ttf wght=400:700 --update-name-table -o inst.ttf
#   python -m fontTools.subset inst.ttf --text-file=chars.txt --layout-features='*' --name-IDs='*' --name-legacy --name-languages='*' --output-file=NotoSansSC-flowgo.ttf
#
# Both fonts are checked in gzip-compressed as .ttf.gz and inflated once at runtime.
# After regenerating <name>.ttf, write <name>.ttf.gz and remove the source .ttf:
#   python -c "import gzip,pathlib; p=pathlib.Path('<name>.ttf'); p.with_name(p.name+'.gz').write_bytes(gzip.compress(p.read_bytes(), 9, mtime=0)); p.unlink()"

import pathlib, re
s=set()
for b1 in range(0xA1,0xF8):
    for b2 in range(0xA1,0xFF):
        try: s.add(bytes([b1,b2]).decode('gb2312'))
        except: pass
# also every CJK char used in the project's sources
for p in pathlib.Path(pathlib.Path(__file__).resolve().parents[4] / 'crates').rglob('*.rs'):
    s.update(re.findall(r'[\u3000-\u303f\u3400-\u9fff\uff00-\uffef]', p.read_text(encoding='utf-8', errors='ignore')))
s.update(chr(c) for c in range(0x20,0x250))
s.update(chr(c) for c in range(0x2000,0x2070))
s.update(chr(c) for c in range(0x3000,0x3040))
s.update(chr(c) for c in range(0xff00,0xfff0))
open('chars.txt','w',encoding='utf-8').write(''.join(sorted(s)))
print(len(s))
