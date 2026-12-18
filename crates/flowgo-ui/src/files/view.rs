use super::{Category, Request, Sort};

/// Only user-controlled display defaults. Never derive this from a live query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewPreferences {
    pub full: [f32; 6],
    pub compact: [f32; 5],
    pub sort: Sort,
    pub reverse: bool,
    pub category: Category,
    pub min_bytes: u64,
    pub modified_days: u32,
    pub preview: bool,
    pub regex: bool,
}

impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            // CPUI uses -1 for the declared width, including the flexible path column.
            full: [-1.; 6],
            compact: [-1.; 5],
            sort: Sort::Name,
            reverse: false,
            category: Category::All,
            min_bytes: 0,
            modified_days: 0,
            preview: false,
            regex: false,
        }
    }
}

impl ViewPreferences {
    pub fn request(&self) -> Request {
        Request {
            sort: self.sort,
            reverse: self.reverse,
            category: self.category,
            min_bytes: self.min_bytes,
            modified_days: self.modified_days,
            ..Default::default()
        }
    }

    pub fn valid(&self) -> bool {
        self.full[0] == -1.
            && self.compact[0] == -1.
            && self
                .full
                .iter()
                .chain(&self.compact)
                .all(|&w| w == -1. || (40. ..=16384.).contains(&w))
            && matches!(self.min_bytes, 0 | 1024 | 1048576 | 104857600)
            && matches!(self.modified_days, 0 | 1 | 7 | 30)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Browser;

    #[test]
    fn explicit_requests_and_existing_tabs_keep_their_own_filters() {
        let view = ViewPreferences {
            sort: Sort::Created,
            reverse: true,
            category: Category::Image,
            min_bytes: 1024,
            modified_days: 7,
            preview: true,
            ..Default::default()
        };
        let mut browser = Browser {
            view,
            ..Default::default()
        };
        let explicit = Request {
            input: "report".into(),
            ..Default::default()
        };
        browser.begin(explicit.clone(), None);
        assert_eq!(browser.request, explicit);
        assert!(browser.preview.open);
        browser.change_tab(Some(1));
        assert_eq!(browser.request, view.request());
        browser.change_tab(Some(0));
        assert_eq!(browser.request, explicit);
        assert_eq!(browser.view, view);
    }

    #[test]
    fn invalid_sizes_and_unknown_filters_are_rejected() {
        let mut view = ViewPreferences::default();
        assert!(view.valid());
        for width in [0., -2., f32::NAN, 100000.] {
            view.full[1] = width;
            assert!(!view.valid());
        }
        view.full[1] = 200.;
        view.compact[0] = 80.;
        assert!(!view.valid());
        view.compact[0] = -1.;
        view.modified_days = 999;
        assert!(!view.valid());
    }
}
