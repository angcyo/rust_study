use anyhow::{Context, Result, bail};
use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use clap::Parser;
use encoding_rs::{Encoding, REPLACEMENT, UTF_8, UTF_16BE, UTF_16LE};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

/// 递归识别目录内文本文件的编码，并转换为目标编码（默认 UTF-8）
#[derive(Parser)]
#[command(version)]
#[command(arg_required_else_help = true)]
struct Args {
    /// 要处理的文件夹
    #[arg(short, long)]
    dir: PathBuf,
    /// 只处理这些扩展名，如 -e txt,csv,java（强烈建议指定）
    #[arg(short, long, value_delimiter = ',')]
    ext: Vec<String>,
    /// 只预览，不写入
    #[arg(short = 'n', long)]
    dry_run: bool,
    /// 转换前把原文件备份为 <文件名>.bak
    #[arg(short, long)]
    backup: bool,
    /// 目标编码，如 utf-8、gbk、gb18030、big5、shift_jis、utf-16le
    #[arg(short, long, default_value = "utf-8", value_parser = parse_target)]
    to: &'static Encoding,
}

enum Outcome {
    Converted(&'static str),
    /// （原编码, 跳过原因）
    Skipped(&'static str, &'static str),
}

fn parse_target(label: &str) -> Result<&'static Encoding, String> {
    Encoding::for_label(label.as_bytes())
        .filter(|&e| e != REPLACEMENT)
        .ok_or_else(|| format!("不支持的编码：{label}"))
}

/// encoding_rs 不提供 UTF-16 编码器，需要自己实现；遇到无法表示的字符返回 None
fn encode(text: &str, to: &'static Encoding) -> Option<Vec<u8>> {
    if to == UTF_16LE || to == UTF_16BE {
        // 写入 BOM，否则之后无法可靠识别
        let units = std::iter::once(0xFEFF).chain(text.encode_utf16());
        return Some(if to == UTF_16LE {
            units.flat_map(u16::to_le_bytes).collect()
        } else {
            units.flat_map(u16::to_be_bytes).collect()
        });
    }
    let (out, _, had_unmappable) = to.encode(text);
    (!had_unmappable).then(|| out.into_owned())
}

/// 返回（编码, 去掉 BOM 后的内容），Err 表示（原编码, 跳过原因）
fn detect(bytes: &[u8]) -> Result<(&'static Encoding, &[u8]), (&'static str, &'static str)> {
    // 1. BOM 是最可靠的依据（UTF-32 LE 的开头与 UTF-16 LE 相同，要先排除）
    if bytes.starts_with(&[0xFF, 0xFE, 0, 0]) || bytes.starts_with(&[0, 0, 0xFE, 0xFF]) {
        return Err(("UTF-32", "不支持"));
    }
    if let Some((encoding, len)) = Encoding::for_bom(bytes) {
        return Ok((encoding, &bytes[len..]));
    }
    // 2. 无 BOM 时，含 NUL 视为二进制
    if bytes.contains(&0) {
        return Err(("未知", "疑似二进制或无 BOM 的 UTF-16"));
    }
    // 3. 合法 UTF-8（ISO-2022-JP 是纯 ASCII 字节，需要例外）
    let has_escape = bytes.windows(2).any(|w| w == b"\x1b$");
    if !has_escape && std::str::from_utf8(bytes).is_ok() {
        return Ok((UTF_8, bytes));
    }
    // 4. 统计特征推测
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, Utf8Detection::Allow);
    // 走到这里的内容要么不是合法 UTF-8，要么带 ISO-2022-JP 转义序列
    if encoding == UTF_8 {
        return Err(("未知", "无法识别"));
    }
    Ok((encoding, bytes))
}

/// `from` 用于带出识别结果，这样即使后续出错也能打印原编码
fn convert(path: &Path, args: &Args, from: &mut &'static str) -> Result<Outcome> {
    let bytes = fs::read(path).context("读取失败")?;
    let (encoding, body) = match detect(&bytes) {
        Ok(found) => found,
        Err((name, why)) => return Ok(Outcome::Skipped(name, why)),
    };
    *from = if encoding == UTF_8 && bytes.is_ascii() {
        "ASCII"
    } else {
        encoding.name()
    };
    if encoding == args.to {
        return Ok(Outcome::Skipped(*from, "已是目标编码"));
    }
    // 严格解码：遇到非法字节返回 None，而不是悄悄替换成 U+FFFD
    let Some(text) = encoding.decode_without_bom_handling_and_without_replacement(body) else {
        return Ok(Outcome::Skipped(*from, "按识别出的编码解码失败"));
    };
    // 解码后仍含 NUL，多半是二进制文件
    if text.contains('\0') {
        return Ok(Outcome::Skipped(*from, "疑似二进制"));
    }
    let Some(output) = encode(&text, args.to) else {
        return Ok(Outcome::Skipped(*from, "含目标编码无法表示的字符"));
    };
    if output == bytes {
        return Ok(Outcome::Skipped(*from, "字节相同，无需改写"));
    }
    if args.dry_run {
        return Ok(Outcome::Converted(*from));
    }

    let perms = fs::metadata(path)?.permissions();
    if perms.readonly() {
        bail!("文件只读");
    }
    if args.backup {
        let mut name = path.as_os_str().to_owned();
        name.push(".bak");
        // create_new：备份已存在时报错，绝不覆盖旧备份
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&name)
            .and_then(|mut f| f.write_all(&bytes))
            .context("备份失败")?;
    }

    // 先写同目录的临时文件，再重命名覆盖，中途崩溃不会留下半个文件
    let parent = path.parent().context("没有父目录")?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(&output)?;
    tmp.as_file().set_permissions(perms)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).context("覆盖原文件失败")?;
    Ok(Outcome::Converted(*from))
}

fn wanted(path: &Path, exts: &[String]) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("bak") {
        return false;
    }
    exts.is_empty()
        || exts
            .iter()
            .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(ext))
}

///
/// @author <a href="mailto:angcyo@126.com">angcyo</a>
/// @date 2026-12-29
///
fn main() -> ExitCode {
    let args = Args::parse();
    if !args.dir.is_dir() {
        eprintln!("错误：{} 不是文件夹", args.dir.display());
        return ExitCode::FAILURE;
    }

    let (mut converted, mut skipped, mut failed) = (0, 0, 0);
    let walker = WalkDir::new(&args.dir)
        .into_iter()
        .filter_entry(|e| e.file_name() != ".git");

    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[错误] {e}");
                failed += 1;
                continue;
            }
        };
        // 默认不跟随符号链接，这里只处理普通文件
        if !entry.file_type().is_file() || !wanted(entry.path(), &args.ext) {
            continue;
        }
        let shown = entry.path().display();
        let mut from = "未知";
        match convert(entry.path(), &args, &mut from) {
            Ok(Outcome::Converted(from)) => {
                println!("[转换] {shown}: {from} → {}", args.to.name());
                converted += 1;
            }
            Ok(Outcome::Skipped(from, why)) => {
                println!("[跳过] {shown}: {from} → 保持不变（{why}）");
                skipped += 1;
            }
            Err(e) => {
                eprintln!("[错误] {shown}: {from} → 未写入（{e:#}）");
                failed += 1;
            }
        }
    }

    let mode = if args.dry_run {
        "（预览，“已转换”表示预计转换）"
    } else {
        ""
    };
    println!("\n===== 统计{mode} =====");
    println!("处理总数：{}", converted + skipped + failed);
    println!("已转换：  {converted}");
    println!(
        "未转换：  {}（跳过 {skipped}，失败 {failed}）",
        skipped + failed
    );
    if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
