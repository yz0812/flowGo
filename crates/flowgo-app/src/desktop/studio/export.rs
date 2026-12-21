use super::*;
use flowgo_files::query::Error;
use std::{
    io::BufWriter,
    sync::atomic::{AtomicUsize, Ordering},
    time::SystemTime,
};

#[derive(Default)]
pub(super) struct Export {
    query: Option<(Request, SystemTime, u64, usize)>,
    written: Arc<AtomicUsize>,
    total: usize,
}
impl Export {
    pub(super) fn capture(d: &Desktop) -> Self {
        let b = &d.file_ops.browser;
        let query = d.file_ops.completed.as_ref().and_then(|(q, clock)| {
            let p = b.result.as_ref()?.as_ref().ok()?;
            (q == &b.request
                && !p.partial
                && p.revision == d.files.revision
                && !flowgo_files::text::explicit(&q.input))
            .then(|| (q.clone(), *clock, p.revision, p.total))
        });
        Self {
            query,
            ..Default::default()
        }
    }
    pub(super) fn is_pending(&self) -> bool {
        self.query.is_some()
    }
}
impl Studio {
    pub(super) fn export_files(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        if field(ui, l("新文件路径", "New output path"), &mut self.path) {
            self.task.stop();
            self.output.clear()
        }
        if self.task.pending.is_some() && self.export.total > 0 {
            hint(
                ui,
                &format!(
                    "{} / {}",
                    self.export.written.load(Ordering::Relaxed),
                    self.export.total
                ),
            );
            return Ok(());
        }
        self.export.total = 0;
        let selected = ui
            .button(format!(
                "{} · {}",
                l("导出所选或当前页", "Export selection or page"),
                self.selection.len()
            ))
            .outline()
            .clicked();
        let mut all = None;
        if let Some((q, clock, rev, count)) = &self.export.query {
            if *rev == d.files.revision {
                hint(
                    ui,
                    &format!("{} · {} · {}", q.input, l("全部匹配", "All matches"), count),
                );
                if button(ui, "导出全部匹配", "Export all matches") {
                    all = Some((q.clone(), *clock, *count));
                }
            } else {
                hint(
                    ui,
                    l(
                        "索引已变化，重新打开文件工具后可导出全部。",
                        "Index changed. Reopen file tools for a full export.",
                    ),
                );
            }
        }
        if !selected && all.is_none() {
            return Ok(());
        }
        let path = PathBuf::from(&self.path);
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "txt" | "json" | "csv")
            || d.index_paused
            || !d.prefs.files.enabled
            || flowgo_core::index::covered(&path, flowgo_core::portable::data_boundary(&d.root))
        {
            return Err(bad());
        }
        let rows = if selected { self.selection(d)? } else { vec![] };
        let total = all.as_ref().map_or(rows.len(), |v| v.2);
        let counter = Arc::new(AtomicUsize::new(0));
        self.export.written = counter.clone();
        self.export.total = total;
        let view = d.files.clone();
        self.output.clear();
        self.task.start(move|ticket|{
            let mut skipped=0;
            let mut n=0;
            let mut result=Ok(());
            flowgo_storage::export_new(&path,|file|{
                let mut w=BufWriter::new(file);
                match ext.as_str() {
                    "csv"=>w.write_all(b"\xef\xbb\xbfpath,bytes\r\n")?,
                    "json"=>w.write_all(b"[\n")?,
                    _=>()
                }
                let mut emit=|h:Hit|->io::Result<()>{
                    if !ticket.current(){return Err(io::ErrorKind::Interrupted.into())}
                    let index=counter.fetch_add(1,Ordering::Relaxed);
                    if index>=total{return Err(io::ErrorKind::InvalidData.into())}
                    if flowgo_files::text::sensitive(&h.path) || view.verify_hit(&h).is_err(){
                        skipped+=1;
                        return Ok(())
                    }
                    let name=h.path.to_str().ok_or(io::ErrorKind::InvalidData)?;
                    let bytes=h.entry.size;
                    match ext.as_str(){
                        "csv"=>write!(w,"\"{}\",{}\r\n",name.replace('"',"\"\""),bytes)?,
                        "json"=>{
                            if n>0{w.write_all(b",\n")?}
                            serde_json::to_writer(&mut w,&serde_json::json!({"path":name,"bytes":bytes,"directory":h.entry.directory}))?;
                        }
                        _=>writeln!(w,"{name}")?
                    }
                    n+=1;
                    Ok(())
                };
                if let Some((q,clock,_))=all{
                    let outcome=view.visit_export(&q,clock,&ticket,|h|{
                        result=emit(h);
                        result.as_ref().map(|_|()).map_err(|_|Error::Cancelled)
                    });
                    result?;
                    outcome.map_err(|_|io::ErrorKind::InvalidData)?;
                }else{
                    for hit in rows{emit(hit)?;}
                }
                if counter.load(Ordering::Relaxed)!=total || n==0 {return Err(io::ErrorKind::InvalidData.into())}
                if ext=="json"{w.write_all(b"\n]\n")?}
                w.flush()
            },||ticket.current()).map_err(ioerr)?;
            Ok(Answer::Output(format!("{} {} · {} {}",l("已导出","Exported"),n,l("跳过敏感或已变化项","Sensitive or stale items skipped"),skipped)))
        })
    }
}
