//! A separate test process keeps language switches isolated from other UI tests.
use flowgo_core::index::{DirectoryError, DirectoryQuery, IndexSettings};
use flowgo_files::query::{Error, NameFilter};
use flowgo_ui::language::{directory_error, directory_offline, query_error, set_english, tr};

#[test]
fn localize_errors_without_changing_aliases_or_query_positions() {
    let settings = IndexSettings {
        enabled: true,
        ..Default::default()
    };
    let alias = "正常";
    let unknown = || {
        let Some(DirectoryQuery::Unavailable(error)) = settings.directory_query("@正常") else {
            panic!("expected unknown alias")
        };
        directory_error(error)
    };
    let error = NameFilter::parse("hello size:abc", std::time::SystemTime::now())
        .err()
        .unwrap();
    assert_eq!(error, Error::Syntax(2, "大小条件无效"));
    use flowgo_core::{
        Destination,
        clipboard::{Content, History},
    };
    use flowgo_tools::Tool;
    use flowgo_ui::{language::tool_message, launcher::clip_targets};
    let mut history = History::default();
    history.record(Content::Text("正常".into()), 10);
    let id = history.rows()[0].id.clone();
    history.favorite(&id);
    history.record(
        Content::Bitmap {
            width: 1,
            height: 1,
            pixels: vec![0; 4].into(),
        },
        12,
    );
    history.record(Content::Files(vec![r"D:\测试\设置.txt".into()]), 15);
    let json = Tool::Json.convert("{\n]", 0).unwrap_err();
    let percent = Tool::Url.convert("中%G1", 1).unwrap_err();
    let units = Tool::Units.convert("1 km to kg", 0).unwrap_err();
    set_english(true);
    assert_eq!(tr("静默自动更新"), "Silent automatic updates");
    assert_eq!(
        tr("联网声明：开启后会连接更新服务器查询版本信息，并在有新版本时下载安装包。"),
        "Network notice: when enabled, connects to the update server to check version information and downloads the installer when a new version is available."
    );
    assert_eq!(tool_message(json), "Invalid JSON · Line 2, column 1");
    assert_eq!(tool_message(percent), "Invalid percent encoding at byte 4");
    assert_eq!(
        tool_message(units),
        "Cannot convert between different dimensions"
    );
    let entries = clip_targets(&history, "", 90);
    assert_eq!(entries[0].title, "正常");
    assert_eq!(entries[0].destination, Destination::Clip { favorite: true });
    assert!(!entries[0].persistent());
    assert_eq!(
        entries[0].keywords,
        "Text · 1 min ago · 2 characters · Favorite"
    );
    assert_eq!(entries[1].title, "设置.txt");
    assert!(entries[1].keywords.ends_with("1 file"));
    let mut launcher = flowgo_ui::launcher::Launcher::default();
    launcher.prefill("clip ".into());
    let results = |h: &History| flowgo_ui::launcher::Results {
        items: clip_targets(h, "", 90),
        ..Default::default()
    };
    launcher.replace(results(&history), false);
    history.favorite(&id);
    launcher.replace(results(&history), true);
    assert_eq!(launcher.selected, 2);
    assert_eq!(launcher.results.items[launcher.selected].title, "正常");
    history.favorite(&id);
    assert_eq!(entries[2].title, "Clipboard image 1 × 1");
    assert_eq!(
        clip_targets(&history, "图片", 90),
        clip_targets(&history, "image", 90)
    );
    for (age, phrase) in [
        (5, "Just now"),
        (3600, "1 hr ago"),
        (86400, "1 day ago"),
        (172800, "2 days ago"),
    ] {
        assert!(
            clip_targets(&history, "正常", 10 + age)[0]
                .keywords
                .contains(phrase)
        );
    }
    assert_eq!(tr(alias), "OK");
    assert_eq!(unknown(), "Folder alias @正常 not found");
    assert_eq!(
        directory_error(DirectoryError::Unavailable(alias.into())),
        "Folder alias @正常 unavailable"
    );
    assert_eq!(
        directory_offline(alias),
        "Folder @正常 is offline or has changed"
    );
    assert_eq!(query_error(error), "Condition 2 · Invalid size filter");
    assert_eq!(
        query_error(Error::Syntax(
            1,
            r#"请使用 @目录 ext:rs content:"关键词"，正文条件放在最后"#
        )),
        r#"Condition 1 · Put the content filter last, e.g. @folder ext:rs content:"keyword""#
    );
    for e in [
        Error::Limit,
        Error::UnknownRoot,
        Error::Unavailable,
        Error::Cancelled,
    ] {
        assert_ne!(query_error(e), e.to_string());
    }
    set_english(false);
    assert_eq!(tool_message(json), "JSON 格式错误 · 第 2 行，第 1 列");
    assert_eq!(tool_message(percent), "第 4 字节处的百分号编码不完整");
    assert_eq!(
        clip_targets(&history, "正常", 90)[0].keywords,
        "文本 · 1 分钟前 · 2 字 · 已收藏"
    );
    assert_eq!(unknown(), "未找到目录别名 @正常");
    assert_eq!(query_error(error), error.to_string());
}
