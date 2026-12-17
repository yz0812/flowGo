//! `flowgo-wasmc <input.wasm> <output.cwasm>`：见库文档。
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn run(input: &Path, output: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(input).map_err(|e| format!("无法读取 {}：{e}", input.display()))?;
    if meta.len() > flowgo_wasmc::MAX_INPUT as u64 {
        return Err("输入超过 32 MiB".into());
    }
    let bytes = std::fs::read(input).map_err(|e| format!("无法读取 {}：{e}", input.display()))?;
    let compiled = flowgo_wasmc::compile(&bytes)?;

    // 先写临时文件再 rename，避免宿主看到半截的 .cwasm。
    let file_name = output
        .file_name()
        .ok_or_else(|| format!("输出路径无效：{}", output.display()))?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp = output.with_file_name(tmp_name);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&compiled)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, output)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("无法写入 {}：{e}", output.display()));
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [input, output] = args.as_slice() else {
        eprintln!("用法：flowgo-wasmc <input.wasm> <output.cwasm>");
        return ExitCode::from(2);
    };
    match run(input, output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
