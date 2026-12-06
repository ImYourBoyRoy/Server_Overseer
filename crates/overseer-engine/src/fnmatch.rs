//! `fnmatch.fnmatchcase`: shell-style globs (`*`, `?`, `[seq]`, `[!seq]`), case sensitive, no path semantics.
//! A backslash is an ordinary character, as in Python. A reversed range inside a set matches nothing.

#[derive(Debug)]
enum Tok {
    Star,
    Any,
    Lit(char),
    Set { negate: bool, items: Vec<(char, char)> },
}

fn compile(pattern: &str) -> Vec<Tok> {
    let p: Vec<char> = pattern.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < p.len() {
        let c = p[i];
        i += 1;
        match c {
            '*' => {
                if !matches!(toks.last(), Some(Tok::Star)) {
                    toks.push(Tok::Star);
                }
            }
            '?' => toks.push(Tok::Any),
            '[' => {
                let mut j = i;
                if j < p.len() && p[j] == '!' {
                    j += 1;
                }
                if j < p.len() && p[j] == ']' {
                    j += 1;
                }
                while j < p.len() && p[j] != ']' {
                    j += 1;
                }
                if j >= p.len() {
                    toks.push(Tok::Lit('['));
                } else {
                    let mut inner = &p[i..j];
                    i = j + 1;
                    let negate = inner.first() == Some(&'!');
                    if negate {
                        inner = &inner[1..];
                    }
                    let mut items = Vec::new();
                    let mut k = 0;
                    while k < inner.len() {
                        if k + 2 < inner.len() && inner[k + 1] == '-' {
                            items.push((inner[k], inner[k + 2]));
                            k += 3;
                        } else {
                            items.push((inner[k], inner[k]));
                            k += 1;
                        }
                    }
                    toks.push(Tok::Set { negate, items });
                }
            }
            other => toks.push(Tok::Lit(other)),
        }
    }
    toks
}

fn one(tok: &Tok, c: char) -> bool {
    match tok {
        Tok::Any => true,
        Tok::Lit(l) => *l == c,
        Tok::Set { negate, items } => items.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *negate,
        Tok::Star => false,
    }
}

pub fn fnmatchcase(name: &str, pattern: &str) -> bool {
    let toks = compile(pattern);
    let s: Vec<char> = name.chars().collect();
    let (mut ti, mut si) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while si < s.len() {
        match toks.get(ti) {
            Some(Tok::Star) => {
                backtrack = Some((ti, si));
                ti += 1;
            }
            Some(t) if one(t, s[si]) => {
                ti += 1;
                si += 1;
            }
            _ => match backtrack {
                Some((bt, bs)) => {
                    backtrack = Some((bt, bs + 1));
                    ti = bt + 1;
                    si = bs + 1;
                }
                None => return false,
            },
        }
    }
    toks[ti..].iter().all(|t| matches!(t, Tok::Star))
}

#[cfg(test)]
mod tests {
    use super::fnmatchcase as m;

    #[test]
    fn globs() {
        assert!(m("nvidia-driver-580-server", "nvidia-driver-*"));
        assert!(m("nvidia-driver-580-open", "nvidia-*-open"));
        assert!(!m("nvidia-driver-580-open", "nvidia-*-open-*"));
        assert!(m("nvidia-open", "nvidia-open"));
        assert!(!m("Nvidia-open", "nvidia-open"));
        assert!(m("abc", "a?c") && !m("ac", "a?c"));
        assert!(m("anything", "*") && m("", "*") && !m("", "?"));
        assert!(m("a**b", "a*b") && m("axxb", "a**b"));
        assert!(m("user@1000.service", "user@*.service"));
        assert!(m("gdm3.service", "gdm*.service") && !m("gdm3", "gdm*.service"));
    }

    #[test]
    fn sets() {
        assert!(m("a1", "a[0-9]") && !m("ab", "a[0-9]"));
        assert!(m("ab", "a[!0-9]") && !m("a1", "a[!0-9]"));
        assert!(m("a]", "a[]]"));
        assert!(m("a[", "a[") && m("a[b", "a[b"));
        assert!(m("a-", "a[x-]") && m("ax", "a[x-]"));
        assert!(!m("a5", "a[9-0]"));
        assert!(m("a\nb", "a*b"), "a star also crosses a line break, as in Python");
        assert!(m("a\\b", "a\\b"), "backslash is literal");
    }

    #[test]
    fn backtracking() {
        assert!(m("aXbXc", "a*X*c") && m("mississippi", "m*iss*ppi") && !m("mississippi", "m*iss*ppx"));
    }
}
