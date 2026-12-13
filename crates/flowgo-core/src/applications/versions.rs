//! Conservative version inference for sibling installation folders.
//! These groups affect display only. No identity or binding is rewritten.
use super::{AppState, Application, Destination, Preferences, SourceKind};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

type Version = [u32; 4];
fn stable(value: &str) -> Option<Version> {
    let mut numbers = [0; 4];
    let mut len = 0;
    for part in value.trim().split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *numbers.get_mut(len)? = part.parse().ok()?;
        len += 1;
    }
    (len >= 2 && numbers != [0; 4]).then_some(numbers)
}

#[derive(Hash, Eq, PartialEq)]
struct FamilyKey {
    product: String,
    company: String,
    directory: PathBuf,
    executable: String,
    prefix: &'static str,
}

fn key(app: &Application, p: &Preferences) -> Option<(FamilyKey, Version)> {
    let id = &app.target.id;
    if app.program_id.as_ref() != Some(id)
        || app.target.path_command
        || app.changed
        || app.elevated
        || app.state(p) != AppState::Included
        || !app.working_dir.as_os_str().is_empty()
        || !app.arguments.is_empty()
        || p.arguments.contains_key(id)
        || !app.sources.iter().any(|s| {
            matches!(
                s.kind,
                SourceKind::ProgramFiles | SourceKind::UserPrograms | SourceKind::Registered
            )
        })
    {
        return None;
    }
    let Destination::Program(path) = &app.target.destination else {
        return None;
    };
    if path != &app.program || !path.is_absolute() {
        return None;
    }
    let product = app.metadata.product.trim().to_lowercase();
    let company = app.metadata.company.trim().to_lowercase();
    if product.is_empty() || company.is_empty() {
        return None;
    }
    let version = stable(&app.metadata.version)?;
    let parent = path.parent()?;
    let tag = parent.file_name()?.to_str()?;
    let prefix = ["app-", "v", ""].into_iter().find(|s| tag.starts_with(s))?;
    if stable(&tag[prefix.len()..])? != version {
        return None;
    }
    let directory = parent.parent()?;
    directory.file_name()?;
    let executable = path.file_name()?.to_str()?.to_lowercase();
    Some((
        FamilyKey {
            product,
            company,
            directory: directory.to_owned(),
            executable,
            prefix,
        },
        version,
    ))
}

pub struct VersionFamily {
    pub members: BTreeSet<String>,
    pub newest: String,
}

impl VersionFamily {
    /// Return the most recently used available member, or the numerically newest release.
    pub fn preferred<'a>(&'a self, p: &'a Preferences, now: u64) -> (&'a str, bool) {
        if !p.private
            && let Some(recent) = p
                .history
                .iter()
                .filter(|h| {
                    h.last <= now && now - h.last < 30 * 86400 && self.members.contains(&h.id)
                })
                .max_by_key(|h| h.last)
        {
            return (&recent.id, true);
        }
        (&self.newest, false)
    }
}

pub fn inferred_versions(apps: &[Application], p: &Preferences) -> Vec<VersionFamily> {
    if !p.auto_versions {
        return vec![];
    }
    let manual = p.version_groups.values().flatten().collect::<BTreeSet<_>>();
    let mut groups = HashMap::<FamilyKey, Vec<(Version, &String)>>::new();
    for app in apps {
        let id = &app.target.id;
        if !p.separate_versions.contains(id)
            && !manual.contains(id)
            && let Some((key, version)) = key(app, p)
        {
            groups.entry(key).or_default().push((version, id));
        }
    }
    groups
        .into_values()
        .filter_map(|mut items| {
            if items.len() < 2 {
                return None;
            }
            items.sort_unstable();
            // Two installations reporting the same release are ambiguous.
            if items.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return None;
            }
            let newest = items.last()?.1.clone();
            let members = items.into_iter().map(|(_, id)| id.clone()).collect();
            Some(VersionFamily { newest, members })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Glyph, Target,
        applications::{AppMetadata, Health, Source},
    };

    fn app(id: &str, v: &str) -> Application {
        let root = PathBuf::from(r"C:\Program Files");
        let path = root.join("Demo").join(v).join("term.exe");
        Application {
            metadata: AppMetadata {
                company: "Synth".into(),
                product: "Term".into(),
                version: v.into(),
                ..Default::default()
            },
            target: Target::new(
                id,
                "Term",
                Glyph::Application,
                Destination::Program(path.clone()),
                "",
            ),
            program_id: Some(id.into()),
            program: path.clone(),
            arguments: String::new(),
            working_dir: Default::default(),
            elevated: false,
            sources: vec![Source {
                kind: SourceKind::ProgramFiles,
                root,
                path,
            }],
            health: Health::Available,
            recommended: true,
            changed: false,
        }
    }

    #[test]
    fn recent_then_numeric_release_and_manual_overrides_win() {
        let apps = [app("a", "2.9.0"), app("b", "2.10.0")];
        let mut p = Preferences::default();
        let groups = inferred_versions(&apps, &p);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].preferred(&p, 10), ("b", false));
        p.record_success("a", 20);
        assert_eq!(groups[0].preferred(&p, 21), ("a", true));
        assert_eq!(groups[0].preferred(&p, 30 * 86400 + 21), ("b", false));
        p.private = true;
        assert_eq!(groups[0].preferred(&p, 21), ("b", false));
        p.separate_versions.insert("a".into());
        assert!(inferred_versions(&apps, &p).is_empty());
        p.separate_versions.clear();
        p.version_groups
            .insert("a".into(), ["a".into(), "c".into()].into());
        assert!(inferred_versions(&apps, &p).is_empty());
        p.version_groups.clear();
        p.auto_versions = false;
        assert!(inferred_versions(&apps, &p).is_empty());
    }

    #[test]
    fn portable_unstable_ambiguous_and_other_channels_stay_independent() {
        let a = app("a", "2.0");
        let b = app("b", "2.1");
        let p = Preferences::default();
        let ignore = |other| assert!(inferred_versions(&[a.clone(), other], &p).is_empty());
        for version in [
            "2.1-beta",
            "2.1+dev",
            "2.0.0.0",
            "0.0",
            "2.1.2.3.4",
            "2",
            "",
        ] {
            ignore(app("b", version));
        }
        let mut other = b.clone();
        other.sources[0].kind = SourceKind::Folder;
        ignore(other);
        let mut other = b.clone();
        other.metadata.company = "Other".into();
        ignore(other);
        let mut other = b.clone();
        other.metadata.version = "2.2".into();
        ignore(other);
        for path in [
            r"C:\Program Files\Preview\2.1\term.exe",
            r"C:\Program Files\Demo\2.1\helper.exe",
            r"C:\Program Files\Demo\v2.1\term.exe",
        ] {
            let mut other = b.clone();
            other.program = path.into();
            other.target.destination = Destination::Program(path.into());
            ignore(other);
        }
        let mut p = p;
        p.arguments.insert("b".into(), vec!["--alternate".into()]);
        assert!(inferred_versions(&[a, b], &p).is_empty());
    }
}
