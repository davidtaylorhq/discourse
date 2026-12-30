use std::borrow::Cow;
use std::sync::OnceLock;

/// A rule in a ruler: a native function, or an extension rule by index into `md.ext`.
#[derive(Clone, Copy)]
pub enum Rule<T: Copy> {
    Native(T),
    Ext(u32),
}

/// markdown-it's `Ruler`: an ordered list of named rules with alternate chains.
pub struct Ruler<T: Copy> {
    rules: Vec<RuleEntry<T>>,
    /// Rules by chain, built on first use after a change.
    cache: OnceLock<Vec<(Cow<'static, str>, Vec<Rule<T>>)>>,
}

struct RuleEntry<T: Copy> {
    name: Cow<'static, str>,
    enabled: bool,
    f: Rule<T>,
    alt: Vec<Cow<'static, str>>,
}

impl<T: Copy> Default for Ruler<T> {
    fn default() -> Self {
        Ruler { rules: Vec::new(), cache: OnceLock::new() }
    }
}

fn alts(alt: &[&'static str]) -> Vec<Cow<'static, str>> {
    alt.iter().map(|a| Cow::Borrowed(*a)).collect()
}

impl<T: Copy> Ruler<T> {
    fn find(&self, name: &str) -> Option<usize> {
        self.rules.iter().position(|r| r.name == name)
    }

    fn index(&self, name: &str) -> usize {
        self.find(name).unwrap_or_else(|| panic!("Parser rule not found: {name}"))
    }

    pub fn push(&mut self, name: &'static str, f: T, alt: &[&'static str]) {
        self.rules.push(RuleEntry { name: name.into(), enabled: true, f: Rule::Native(f), alt: alts(alt) });
        self.cache = OnceLock::new();
    }

    pub fn at(&mut self, name: &'static str, f: T, alt: &[&'static str]) {
        let i = self.index(name);
        self.rules[i].f = Rule::Native(f);
        self.rules[i].alt = alts(alt);
        self.cache = OnceLock::new();
    }

    pub fn before(&mut self, before: &str, name: &'static str, f: T, alt: &[&'static str]) {
        let i = self.index(before);
        self.rules.insert(i, RuleEntry { name: name.into(), enabled: true, f: Rule::Native(f), alt: alts(alt) });
        self.cache = OnceLock::new();
    }

    pub fn after(&mut self, after: &str, name: &'static str, f: T, alt: &[&'static str]) {
        let i = self.index(after);
        self.rules.insert(i + 1, RuleEntry { name: name.into(), enabled: true, f: Rule::Native(f), alt: alts(alt) });
        self.cache = OnceLock::new();
    }

    /// Adds an extension rule. `before`/`after` name an existing rule; `None` pushes.
    pub fn insert_ext(&mut self, name: String, id: u32, before: Option<&str>, after: Option<&str>, alt: &[String]) -> Result<(), String> {
        let at = match (before, after) {
            (Some(b), _) => self.find(b).ok_or_else(|| format!("rule not found: {b}"))?,
            (_, Some(a)) => self.find(a).ok_or_else(|| format!("rule not found: {a}"))? + 1,
            _ => self.rules.len(),
        };
        let alt = alt.iter().map(|a| Cow::Owned(a.clone())).collect();
        self.rules.insert(at, RuleEntry { name: name.into(), enabled: true, f: Rule::Ext(id), alt });
        self.cache = OnceLock::new();
        Ok(())
    }

    pub fn disable(&mut self, name: &str) {
        let i = self.index(name);
        self.rules[i].enabled = false;
        self.cache = OnceLock::new();
    }

    /// `enableOnly(keep)` followed by `enable(also)`; unknown names are ignored.
    pub fn enable_only(&mut self, keep: &[&str], also: &[String]) {
        for r in &mut self.rules {
            r.enabled = keep.contains(&r.name.as_ref()) || also.iter().any(|a| *a == r.name);
        }
        self.cache = OnceLock::new();
    }

    pub fn names(&self) -> Vec<&str> {
        self.rules.iter().filter(|r| r.enabled).map(|r| r.name.as_ref()).collect()
    }

    fn compile(&self) -> Vec<(Cow<'static, str>, Vec<Rule<T>>)> {
        let mut chains: Vec<Cow<'static, str>> = vec![Cow::Borrowed("")];
        for r in &self.rules {
            if r.enabled {
                for a in &r.alt {
                    if !chains.contains(a) {
                        chains.push(a.clone());
                    }
                }
            }
        }
        chains
            .into_iter()
            .map(|chain| {
                let fs = self.rules.iter().filter(|r| r.enabled && (chain.is_empty() || r.alt.contains(&chain))).map(|r| r.f).collect();
                (chain, fs)
            })
            .collect()
    }

    #[inline]
    pub fn get_rules(&self, chain: &str) -> &[Rule<T>] {
        self.cache.get_or_init(|| self.compile()).iter().find(|(c, _)| c == chain).map(|(_, v)| v.as_slice()).unwrap_or(&[])
    }
}
