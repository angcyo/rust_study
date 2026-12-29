# encoding_as_cli

```shell
递归识别目录内文本文件的编码，并转换为目标编码（默认 UTF-8）

Usage: encoding_as_cli.exe [OPTIONS] --dir <DIR>

Options:
  -d, --dir <DIR>  要处理的文件夹
  -e, --ext <EXT>  只处理这些扩展名，如 -e txt,csv,java（强烈建议指定）
  -n, --dry-run    只预览，不写入
  -b, --backup     转换前把原文件备份为 <文件名>.bak
  -t, --to <TO>    目标编码，如 utf-8、gbk、gb18030、big5、shift_jis、utf-16le [default: utf-8]
  -h, --help       Print help
  -V, --version    Print version
```