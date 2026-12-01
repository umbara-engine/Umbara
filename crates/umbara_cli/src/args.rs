//! A command's arguments: positional ones, `--name value` options (repeatable) and flags.

use std::collections::HashMap;

pub struct Args {
    pub positional: Vec<String>,
    options: HashMap<String, Vec<String>>,
}

impl Args {
    /// `flags` are the options that take no value.
    pub fn parse(args: &[String], flags: &[&str]) -> Result<Args, String> {
        let mut out = Args {
            positional: Vec::new(),
            options: HashMap::new(),
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let name = a
                .strip_prefix("--")
                .or_else(|| a.strip_prefix('-').filter(|n| n.len() == 1));
            match name {
                Some(n) if flags.contains(&n) => {
                    out.options.entry(n.to_owned()).or_default();
                }
                Some(n) => {
                    let (n, v) = match n.split_once('=') {
                        Some((n, v)) => (n.to_owned(), v.to_owned()),
                        None => (
                            n.to_owned(),
                            it.next()
                                .ok_or_else(|| format!("--{n} needs a value"))?
                                .clone(),
                        ),
                    };
                    out.options.entry(n).or_default().push(v);
                }
                None => out.positional.push(a.clone()),
            }
        }
        Ok(out)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.options.get(name)?.last().map(String::as_str)
    }

    pub fn all(&self, name: &str) -> &[String] {
        self.options.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn number(&self, name: &str, default: f32) -> Result<f32, String> {
        match self.get(name) {
            Some(v) => v
                .parse()
                .map_err(|_| format!("--{name}: {v:?} isn't a number")),
            None => Ok(default),
        }
    }

    /// Every `--size WxH` (several, or `WxH,WxH`); `default` without one.
    pub fn sizes(&self, default: [u32; 2]) -> Result<Vec<[u32; 2]>, String> {
        let mut out = Vec::new();
        for v in self.all("size") {
            for one in v.split(',').map(str::trim).filter(|x| !x.is_empty()) {
                let (w, h) = one
                    .split_once(['x', 'X'])
                    .ok_or_else(|| format!("--size: {one:?} isn't WxH"))?;
                let n = |s: &str| {
                    s.trim()
                        .parse::<u32>()
                        .map_err(|_| format!("--size: {one:?} isn't WxH"))
                };
                out.push([n(w)?.max(1), n(h)?.max(1)]);
            }
        }
        if out.is_empty() {
            out.push(default);
        }
        Ok(out)
    }
}
