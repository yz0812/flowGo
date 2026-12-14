use super::*;
use flowgo_core::{Generation, diagnostics::report::Period};

fn fixture() -> Disk {
    Disk {
        dir: std::env::temp_dir()
            .join(Operation::begin().id())
            .join("logs"),
        file_cap: FILE_CAP,
        total_cap: TOTAL_CAP,
    }
}
fn event() -> Event {
    Event::failure(Module::Action, Stage::Execute, Code::LaunchFailed, Some(2))
}

#[test]
fn report_regenerates_allowed_fields_and_only_exports_the_preview() -> io::Result<()> {
    let mut disk = fixture();
    let at = 12 * DAILY + 100;
    let e = event();
    disk.append(e, at - 1)?;
    disk.append(e, at - 901)?;
    disk.append(e, at + 1)?;
    disk.append(event(), at)?;
    let mut wrong = e;
    wrong.module = Module::Mcp;
    disk.append(wrong, at)?;
    wrong.module = Module::Action;
    wrong.level = Level::Warn;
    disk.append(wrong, at)?;
    let path = disk.dir.join("flowgo-12-0.jsonl");
    let mut extra = serde_json::to_value(Entry::new(e, at))?;
    extra["unexpected"] = serde_json::json!("private_search_and_arguments");
    let mut file = File::options().append(true).open(&path)?;
    writeln!(file, "{extra}")?;
    for column in [
        "operation",
        "version",
        "module",
        "stage",
        "event",
        "level",
        "result",
    ] {
        let mut bad = extra.clone();
        bad[column] = serde_json::json!("private_search_and_arguments");
        writeln!(file, "{bad}")?;
    }
    writeln!(file, "malformed")?;
    writeln!(file, "{}", "0".repeat(5000))?;
    drop(file);
    let gen_id = Generation::default();
    let ticket = gen_id.begin();
    let filter = Filter {
        period: Period::QuarterHour,
        level: Some(Level::Error),
        module: Some(Module::Action),
        operation: e.operation.id()[..9].to_uppercase(),
    };
    let draft = Report::empty(filter, at);
    let buffers = snapshot(&disk, &draft, &ticket)?;
    let report = decode(draft, buffers, &ticket)?;
    assert_eq!(report.skipped, 9);
    assert_eq!(report.entries.len(), 2);
    assert_eq!(report.entries[0].utc_s, at);
    assert_eq!(report.entries[1].utc_s, at - 1);
    let parent = disk.dir.parent().unwrap();
    let out = parent.join("report.jsonl");
    assert!(!out.exists());
    assert!(save(&disk.dir.join("report.jsonl"), &disk.dir, &report).is_err());
    assert!(save(&out.with_extension("txt"), &disk.dir, &report).is_err());
    disk.maintain(at, 0, true)?;
    save(&out, &disk.dir, &report)?;
    let exported = fs::read_to_string(&out)?;
    assert_eq!(exported.len(), report.bytes);
    assert_eq!(exported.lines().count(), 2);
    for (line, entry) in exported.lines().zip(&report.entries) {
        assert_eq!(line, serde_json::to_string(entry)?);
        assert!(!line.contains("private_search") && !line.contains("unexpected"));
    }
    assert!(save(&out, &disk.dir, &report).is_err());
    assert_eq!(fs::read_to_string(out)?, exported);
    fs::remove_dir_all(parent)
}

#[test]
fn cancellation_scope_and_forged_operation_are_rejected() -> io::Result<()> {
    let ticket = Generation::default();
    let mut disk = fixture();
    let at = now();
    disk.append(event(), at)?;
    let draft = Report::empty(Filter::default(), at);
    let current = ticket.begin();
    let buffers = snapshot(&disk, &draft, &current)?;
    ticket.cancel();
    assert!(snapshot(&disk, &draft, &current).is_err());
    assert!(decode(draft, buffers, &current).is_err());
    let parent = disk.dir.parent().unwrap();
    let mut unsafe_row = Entry::new(event(), at);
    unsafe_row.operation = "not-an-id".into();
    let mut report = Report::empty(Filter::default(), at);
    report.entries.push(unsafe_row);
    let file = parent.join("failed.jsonl");
    assert!(save(&file, &disk.dir, &report).is_err());
    assert!(!file.exists());
    let path = disk.dir.join(format!("flowgo-{}-0.jsonl", at / DAILY));
    fs::hard_link(&path, parent.join("alias"))?;
    assert!(snapshot(&disk, &report, &ticket.begin()).is_err());
    fs::remove_dir_all(parent)
}

#[test]
fn writer_orders_clear_and_queries_and_rejects_invalid_filters() -> io::Result<()> {
    let disk = fixture();
    let log = Log::open(disk.dir.clone());
    let generation = Generation::default();
    log.detail(Some(Level::Debug));
    let mut entry = event();
    entry.level = Level::Info;
    log.writer().record(entry);
    let invalid = Filter {
        operation: "path/query".into(),
        ..Default::default()
    };
    assert!(log.report(invalid, generation.begin()).is_err());
    let read = || {
        log.report(Filter::default(), generation.begin())?
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
    };
    let report = read()?;
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].operation, entry.operation.id());
    assert!(log.clear());
    assert!(read()?.entries.is_empty());
    drop(log);
    fs::remove_dir_all(disk.dir.parent().unwrap())
}

#[test]
fn unreadable_settings_have_a_filterable_volatile_failure_only() -> io::Result<()> {
    let disk = fixture();
    let log = Log::open(disk.dir.clone());
    let operation = log.settings_load_failure(Some(5));
    log.configure(false, true);
    log.writer().record(event());
    let generation = Generation::default();
    let read = |module| {
        log.report(
            Filter {
                module,
                operation: operation.clone(),
                ..Default::default()
            },
            generation.begin(),
        )?
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
    };
    let report = read(Some(Module::Settings))?;
    assert_eq!(report.entries.len(), 1);
    let row = &report.entries[0];
    assert_eq!(row.stage, Stage::Start);
    assert_eq!(row.event, Some(Code::LoadFailed));
    assert_eq!(row.os_error, Some(5));
    assert_eq!(report.bytes, serde_json::to_vec(row)?.len() + 1);
    assert!(read(Some(Module::Desktop))?.entries.is_empty());
    assert!(disk.files()?.is_empty());
    assert!(log.clear());
    assert!(read(None)?.entries.is_empty());
    drop(log);
    fs::remove_dir_all(disk.dir.parent().unwrap())
}
