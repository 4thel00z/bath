#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Env,
    Profiles,
    Library,
    Defs,
    Export,
    Help,
}

pub const TABS: [Tab; 6] = [
    Tab::Env,
    Tab::Profiles,
    Tab::Library,
    Tab::Defs,
    Tab::Export,
    Tab::Help,
];

impl Tab {
    fn index(self) -> usize {
        TABS.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub fn next(self) -> Tab {
        TABS[(self.index() + 1) % TABS.len()]
    }

    pub fn prev(self) -> Tab {
        TABS[(self.index() + TABS.len() - 1) % TABS.len()]
    }

    /// Tab for Alt+1..6.
    pub fn from_digit(c: char) -> Option<Tab> {
        let n = c.to_digit(10)? as usize;
        TABS.get(n.checked_sub(1)?).copied()
    }

    pub fn is_buffer(self) -> bool {
        matches!(self, Tab::Env | Tab::Library | Tab::Defs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_and_prev_wrap() {
        assert_eq!(Tab::Help.next(), Tab::Env);
        assert_eq!(Tab::Env.prev(), Tab::Help);
        assert_eq!(Tab::Profiles.prev(), Tab::Env);
    }

    #[test]
    fn digits_map_to_tabs() {
        assert_eq!(Tab::from_digit('1'), Some(Tab::Env));
        assert_eq!(Tab::from_digit('6'), Some(Tab::Help));
        assert_eq!(Tab::from_digit('0'), None);
        assert_eq!(Tab::from_digit('7'), None);
    }
}
