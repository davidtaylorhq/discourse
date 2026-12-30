use std::borrow::Cow;

pub type Str = Cow<'static, str>;

#[derive(Clone, Debug, Default)]
pub struct Token {
    pub ttype: Str,
    pub tag: Str,
    pub attrs: Vec<(Str, String)>,
    pub map: Option<[usize; 2]>,
    pub nesting: i8,
    pub level: i32,
    pub children: Option<Vec<Token>>,
    pub content: String,
    pub markup: String,
    pub info: String,
    pub block: bool,
    pub hidden: bool,
    /// `meta === "bbcode"` on inline bbcode text tokens.
    pub meta_bbcode_text: bool,
    /// `meta.bbcode` on block bbcode tokens.
    pub meta_bbcode_tag: Option<String>,
    /// Discourse paragraph/newline extension.
    pub leading_space: bool,
    /// Discourse watched-words marker.
    pub skip_replace: bool,
    /// Extension `meta`, with the index of the extension that set it.
    pub ext_meta: Option<Box<(u16, String)>>,
}

impl Token {
    pub fn new(ttype: impl Into<Str>, tag: impl Into<Str>, nesting: i8) -> Token {
        Token { ttype: ttype.into(), tag: tag.into(), nesting, ..Default::default() }
    }

    pub fn text(content: impl Into<String>) -> Token {
        let mut t = Token::new("text", "", 0);
        t.content = content.into();
        t
    }

    #[inline]
    pub fn is(&self, ttype: &str) -> bool {
        self.ttype == ttype
    }

    pub fn attr_index(&self, name: &str) -> Option<usize> {
        self.attrs.iter().position(|(n, _)| n == name)
    }

    pub fn attr_get(&self, name: &str) -> Option<&str> {
        self.attr_index(name).map(|i| self.attrs[i].1.as_str())
    }

    pub fn attr_push(&mut self, name: impl Into<Str>, value: impl Into<String>) {
        self.attrs.push((name.into(), value.into()));
    }

    pub fn attr_set(&mut self, name: impl Into<Str>, value: impl Into<String>) {
        let name = name.into();
        match self.attr_index(&name) {
            Some(i) => self.attrs[i] = (name, value.into()),
            None => self.attrs.push((name, value.into())),
        }
    }

    pub fn attr_join(&mut self, name: impl Into<Str>, value: &str) {
        let name = name.into();
        match self.attr_index(&name) {
            Some(i) => {
                let v = &mut self.attrs[i].1;
                v.push(' ');
                v.push_str(value);
            }
            None => self.attrs.push((name, value.to_string())),
        }
    }
}
