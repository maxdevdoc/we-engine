//! WGSL compatibility pass for WebKit (WE-0002).
//!
//! WebKit (iOS 27 Safari) rejects a function-scope `let` whose type is a handle
//! (texture, sampler, binding array): `'texture_2d<f32>' cannot be used as the
//! type of a 'let'`. Bevy 0.20 shaders (`pbr_fragment.wesl`, `pbr_prepass.wesl`, …)
//! contain exactly that:
//!
//! ```wgsl
//! let texture = pbr_bindings::base_color_texture;
//! let sampler_ = pbr_bindings::base_color_sampler;
//! textureSample(texture, sampler_, uv)
//! ```
//!
//! The pass removes such a `let` and replaces every use of the local name inside
//! its lexical scope with the global it aliases. Line numbers are preserved (the
//! removed statement becomes blank), so browser compilation messages still point
//! at the right lines.
//!
//! The analysis is a small lexer plus a scope stack — not a full WGSL parser —
//! so it only rewrites the one shape it understands (`let NAME [: T] = IDENT;`)
//! and leaves everything else untouched.

use std::collections::HashMap;

/// Diagnostic code for handle-typed `let` (see `docs/decisions/0001-bevy.md`, wall 2).
pub const WE_0002: &str = "WE-0002";

/// A WebKit-incompatible pattern found in WGSL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    /// Stable diagnostic code (`WE-0002`).
    pub code: &'static str,
    /// 1-based line.
    pub line: usize,
    /// 1-based column (in bytes).
    pub column: usize,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub hint: String,
    /// `true` if [`fix_wgsl_webkit`] rewrites it automatically.
    pub auto_fixable: bool,
}

impl core::fmt::Display for Issue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} {}:{} {} (hint: {})", self.code, self.line, self.column, self.message, self.hint)
    }
}

/// Result of [`fix_wgsl_webkit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixed {
    /// Rewritten source.
    pub code: String,
    /// Number of `let` statements inlined.
    pub lets_inlined: usize,
}

/// Lists every pattern in `src` known to break WebKit's WGSL compiler.
pub fn check_wgsl_webkit(src: &str) -> Vec<Issue> {
    analyze(src).issues
}

/// Rewrites `src` so WebKit accepts it. Returns `None` if nothing had to change.
pub fn fix_wgsl_webkit(src: &str) -> Option<Fixed> {
    let a = analyze(src);
    if a.edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(src.len());
    let mut pos = 0;
    for e in &a.edits {
        out.push_str(&src[pos..e.start]);
        out.push_str(&e.text);
        pos = e.end;
    }
    out.push_str(&src[pos..]);
    Some(Fixed { code: out, lets_inlined: a.lets_inlined })
}

// ---------------------------------------------------------------- lexer

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ident,
    Number,
    Punct(u8),
}

#[derive(Clone, Copy, Debug)]
struct Tok {
    kind: Kind,
    start: usize,
    end: usize,
    line: usize,
    col: usize,
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}
fn is_ident_cont(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

fn lex(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let mut toks = Vec::new();
    let (mut i, mut line, mut line_start) = (0usize, 1usize, 0usize);
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
            line_start = i;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            // WGSL block comments nest.
            let mut depth = 0usize;
            while i < b.len() {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] == b'\n' {
                        line += 1;
                        line_start = i + 1;
                    }
                    i += 1;
                }
            }
        } else {
            let start = i;
            let kind = if is_ident_start(c) {
                while i < b.len() && is_ident_cont(b[i]) {
                    i += 1;
                }
                Kind::Ident
            } else if c.is_ascii_digit() {
                while i < b.len() && (is_ident_cont(b[i]) || b[i] == b'.') {
                    i += 1;
                }
                Kind::Number
            } else {
                i += 1;
                Kind::Punct(c)
            };
            toks.push(Tok { kind, start, end: i, line, col: start - line_start + 1 });
        }
    }
    toks
}

// ---------------------------------------------------------------- declaration order

/// The module-scope declarations of `src` in a canonical order; `None` if `src` already has it or is left alone.
///
/// Bevy composes a shader from its imports in an order that differs from one page load to the next (hash-map
/// iteration with a random seed): the same lines, shuffled. Browsers cache compiled shaders by their text, so on
/// iPhone 11 the 75 KB PBR shaders were compiled again (1.3-1.5 s each) in about every second load that should
/// have been served from the cache (ADR 0027). The order here depends only on the declarations themselves: a
/// declaration comes after everything it mentions, and among those that may come next the one whose text sorts
/// first is taken. WGSL gives module-scope order no meaning, so the shader is the same.
///
/// Left alone: a source with comments between its declarations (hand-written: its text does not vary), and
/// anything this splitter does not understand.
pub fn canonical_order(src: &str) -> Option<String> {
    let toks = lex(src);
    let text = |t: &Tok| &src[t.start..t.end];
    // split into declarations: each ends at a `;` or a closing `}` at depth 0
    let mut items: Vec<(usize, usize)> = Vec::new(); // token ranges [first, last]
    let (mut depth, mut first) = (0i32, 0usize);
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            Kind::Punct(b'{') | Kind::Punct(b'(') | Kind::Punct(b'[') => depth += 1,
            Kind::Punct(b'}') | Kind::Punct(b')') | Kind::Punct(b']') => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return None;
        }
        let closes = match t.kind {
            Kind::Punct(b';') => depth == 0,
            // `struct S { .. };` keeps its optional semicolon
            Kind::Punct(b'}') => depth == 0 && toks.get(i + 1).is_none_or(|n| n.kind != Kind::Punct(b';')),
            _ => false,
        };
        if closes {
            items.push((first, i));
            first = i + 1;
        }
    }
    if depth != 0 || first != toks.len() || items.len() < 2 {
        return None;
    }
    // only whitespace between declarations (no comments: see above)
    let mut at = 0;
    for &(a, b) in &items {
        if !src[at..toks[a].start].trim().is_empty() {
            return None;
        }
        at = toks[b].end;
    }
    if !src[at..].trim().is_empty() {
        return None;
    }
    // what each declares
    let mut directives: Vec<usize> = Vec::new();
    let mut names: Vec<Option<&str>> = Vec::with_capacity(items.len());
    for (n, &(a, b)) in items.iter().enumerate() {
        let mut i = a;
        // attributes: `@name` or `@name(..)`
        while i <= b && toks[i].kind == Kind::Punct(b'@') {
            i += 2;
            if i <= b && toks[i].kind == Kind::Punct(b'(') {
                let mut d = 0;
                while i <= b {
                    match toks[i].kind {
                        Kind::Punct(b'(') => d += 1,
                        Kind::Punct(b')') => d -= 1,
                        _ => {}
                    }
                    i += 1;
                    if d == 0 {
                        break;
                    }
                }
            }
        }
        if i > b || toks[i].kind != Kind::Ident {
            return None;
        }
        let ident_at = |j: usize| (j <= b && toks[j].kind == Kind::Ident).then(|| text(&toks[j]));
        let name = match text(&toks[i]) {
            "enable" | "requires" | "diagnostic" if i == a => {
                directives.push(n);
                None
            }
            "const_assert" => None,
            "struct" | "fn" | "alias" | "const" | "override" => Some(ident_at(i + 1)?),
            "var" => {
                let mut j = i + 1;
                if j <= b && toks[j].kind == Kind::Punct(b'<') {
                    while j <= b && toks[j].kind != Kind::Punct(b'>') {
                        j += 1;
                    }
                    j += 1;
                }
                Some(ident_at(j)?)
            }
            _ => return None,
        };
        names.push(name);
    }
    let by_name: HashMap<&str, usize> = names.iter().enumerate().filter_map(|(n, x)| x.map(|x| (x, n))).collect();
    if by_name.len() != names.iter().flatten().count() {
        return None; // a name declared twice: not valid WGSL, not ours to sort
    }
    // a declaration waits for every other declaration whose name it mentions
    let mut waits = vec![0usize; items.len()];
    let mut unblocks: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    for (n, &(a, b)) in items.iter().enumerate() {
        let mut seen: Vec<usize> = toks[a..=b]
            .iter()
            .filter(|t| t.kind == Kind::Ident)
            .filter_map(|t| by_name.get(text(t)).copied())
            .filter(|&m| m != n)
            .collect();
        seen.sort_unstable();
        seen.dedup();
        waits[n] = seen.len();
        for m in seen {
            unblocks[m].push(n);
        }
    }
    let body = |n: usize| &src[toks[items[n].0].start..toks[items[n].1].end];
    let is_directive = |n: usize| directives.contains(&n);
    let mut ready: std::collections::BTreeSet<(&str, usize)> =
        (0..items.len()).filter(|&n| waits[n] == 0 && !is_directive(n)).map(|n| (body(n), n)).collect();
    let mut order: Vec<usize> = directives.clone();
    while let Some(next) = ready.pop_first() {
        order.push(next.1);
        for &m in &unblocks[next.1] {
            waits[m] -= 1;
            if waits[m] == 0 && !is_directive(m) {
                ready.insert((body(m), m));
            }
        }
    }
    if order.len() != items.len() {
        return None; // names that mention each other (a local named like a global): leave the source as it is
    }
    let mut out = String::with_capacity(src.len() + items.len());
    for n in order {
        out.push_str(body(n));
        out.push_str("\n\n");
    }
    out.pop();
    (out != src).then_some(out)
}

// ---------------------------------------------------------------- analysis

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandleKind {
    /// texture_*, sampler, sampler_comparison
    Single,
    /// binding_array<texture_*/sampler>
    Array,
}

#[derive(Clone, Debug)]
enum Binding {
    /// Local `let` aliasing a handle global: uses are replaced by the target.
    Alias(String),
    /// Function parameter of handle type (a `let` aliasing it is inlined, name kept).
    HandleParam,
    /// Any other local: hides outer bindings and globals of the same name.
    Shadow,
}

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

struct Analysis {
    edits: Vec<Edit>,
    issues: Vec<Issue>,
    lets_inlined: usize,
}

fn handle_type(type_name: &str, aliases: &HashMap<&str, HandleKind>) -> Option<HandleKind> {
    if type_name.starts_with("texture_") || type_name == "sampler" || type_name == "sampler_comparison" {
        Some(HandleKind::Single)
    } else if type_name == "binding_array" {
        Some(HandleKind::Array)
    } else {
        aliases.get(type_name).copied()
    }
}

fn analyze(src: &str) -> Analysis {
    let toks = lex(src);
    let text = |t: &Tok| &src[t.start..t.end];
    let is_p = |i: usize, p: u8| toks.get(i).is_some_and(|t| t.kind == Kind::Punct(p));

    // Pass 1: module-scope handle globals and type aliases.
    let mut type_aliases: HashMap<&str, HandleKind> = HashMap::new();
    let mut globals: HashMap<&str, HandleKind> = HashMap::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < toks.len() {
        match toks[i].kind {
            Kind::Punct(b'{') => depth += 1,
            Kind::Punct(b'}') => depth -= 1,
            Kind::Ident if depth == 0 && text(&toks[i]) == "alias" => {
                // alias NAME = TYPE
                if let (Some(n), true, Some(t)) = (toks.get(i + 1), is_p(i + 2, b'='), toks.get(i + 3)) {
                    if let Some(k) = handle_type(text(t), &type_aliases) {
                        type_aliases.insert(text(n), k);
                    }
                }
            }
            Kind::Ident if depth == 0 && text(&toks[i]) == "var" => {
                // var[<space, access>] NAME : TYPE
                let mut j = i + 1;
                if is_p(j, b'<') {
                    while j < toks.len() && !is_p(j, b'>') {
                        j += 1;
                    }
                    j += 1;
                }
                if let (Some(n), true, Some(t)) = (toks.get(j), is_p(j + 1, b':'), toks.get(j + 2)) {
                    if n.kind == Kind::Ident {
                        if let Some(k) = handle_type(text(t), &type_aliases) {
                            globals.insert(text(n), k);
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    let mut out = Analysis { edits: Vec::new(), issues: Vec::new(), lets_inlined: 0 };
    if globals.is_empty() {
        return out;
    }

    // Pass 2: function bodies.
    let mut scopes: Vec<HashMap<&str, Binding>> = Vec::new();
    // Declaration whose name becomes visible at the next `;` of this scope depth.
    let mut pending: Option<(&str, usize)> = None;
    let mut params: Vec<(&str, Binding)> = Vec::new();
    let mut in_fn_header = false;

    // Resolve an identifier to a handle: Some((replacement target, kind)) or None.
    fn resolve<'s>(
        name: &'s str,
        scopes: &[HashMap<&'s str, Binding>],
        globals: &HashMap<&'s str, HandleKind>,
    ) -> Option<(String, HandleKind)> {
        for s in scopes.iter().rev() {
            match s.get(name) {
                Some(Binding::Alias(t)) => return Some((t.clone(), HandleKind::Single)),
                Some(Binding::HandleParam) => return Some((name.to_string(), HandleKind::Single)),
                Some(Binding::Shadow) => return None,
                None => {}
            }
        }
        globals.get(name).map(|k| (name.to_string(), *k))
    }

    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        match t.kind {
            Kind::Punct(b'{') => {
                let mut scope = HashMap::new();
                if in_fn_header {
                    scope.extend(params.drain(..));
                    in_fn_header = false;
                }
                scopes.push(scope);
            }
            Kind::Punct(b'}') => {
                scopes.pop();
                if pending.is_some_and(|(_, d)| d > scopes.len()) {
                    pending = None;
                }
            }
            Kind::Punct(b';') => {
                if let Some((name, d)) = pending {
                    if d == scopes.len() {
                        if let Some(s) = scopes.last_mut() {
                            s.insert(name, Binding::Shadow);
                        }
                        pending = None;
                    }
                }
            }
            Kind::Ident if scopes.is_empty() => {
                // Function header: collect parameters `NAME : TYPE`.
                if text(&t) == "fn" {
                    in_fn_header = true;
                    params.clear();
                } else if in_fn_header && is_p(i + 1, b':') && [b'(', b',', b')'].iter().any(|p| is_p(i.wrapping_sub(1), *p)) {
                    let b = match toks.get(i + 2).and_then(|ty| handle_type(text(ty), &type_aliases)) {
                        Some(_) => Binding::HandleParam,
                        None => Binding::Shadow,
                    };
                    params.push((text(&t), b));
                }
            }
            Kind::Ident if matches!(text(&t), "let" | "var" | "const") => {
                let decl_is_let = text(&t) == "let";
                let mut j = i + 1;
                if is_p(j, b'<') {
                    while j < toks.len() && !is_p(j, b'>') {
                        j += 1;
                    }
                    j += 1;
                }
                let Some(name_tok) = toks.get(j).copied().filter(|n| n.kind == Kind::Ident) else {
                    i += 1;
                    continue;
                };
                let name = text(&name_tok);
                // find `=` and the terminating `;` at this nesting level
                let mut k = j + 1;
                let mut nest = 0i32;
                let mut eq = None;
                while k < toks.len() {
                    match toks[k].kind {
                        Kind::Punct(b'(' | b'[' | b'{') => nest += 1,
                        Kind::Punct(b')' | b']' | b'}') => {
                            if nest == 0 {
                                break;
                            }
                            nest -= 1;
                        }
                        Kind::Punct(b'=') if nest == 0 && eq.is_none() => eq = Some(k),
                        Kind::Punct(b';') if nest == 0 => break,
                        _ => {}
                    }
                    k += 1;
                }
                let semi = k;
                let rhs = eq.map(|e| (e + 1, semi));

                // Is the initializer a handle?
                let mut handled = false;
                if let Some((a, b)) = rhs {
                    let single_ident = b == a + 1 && toks[a].kind == Kind::Ident && !is_p(a + 1, b'(');
                    let head = (b > a && toks[a].kind == Kind::Ident).then(|| text(&toks[a]));
                    let resolved = head.and_then(|h| resolve(h, &scopes, &globals));
                    match resolved {
                        Some((target, HandleKind::Single)) if single_ident => {
                            if decl_is_let && is_p(semi, b';') {
                                // Inline: drop the statement, alias the name.
                                out.edits.push(Edit {
                                    start: t.start,
                                    end: toks[semi].end,
                                    text: src[t.start..toks[semi].end].chars().filter(|c| *c == '\n').collect(),
                                });
                                if let Some(s) = scopes.last_mut() {
                                    s.insert(name, Binding::Alias(target.clone()));
                                }
                                out.lets_inlined += 1;
                                out.issues.push(Issue {
                                    code: WE_0002,
                                    line: t.line,
                                    column: t.col,
                                    message: format!("handle-typed `let {name}` aliases `{target}`; WebKit rejects handle types in `let`"),
                                    hint: format!("use `{target}` directly instead of `{name}` (auto-fixed by we-compat)"),
                                    auto_fixable: true,
                                });
                                handled = true;
                                i = semi + 1;
                            }
                        }
                        Some((target, HandleKind::Array)) if is_p(a + 1, b'[') => {
                            out.issues.push(Issue {
                                code: WE_0002,
                                line: t.line,
                                column: t.col,
                                message: format!("handle-typed `{} {name}` indexes binding array `{target}`; WebKit rejects handle types in `let`", text(&t)),
                                hint: format!("index `{target}[…]` at each use instead of storing the element in `{name}`"),
                                auto_fixable: false,
                            });
                        }
                        Some((target, _)) => {
                            out.issues.push(Issue {
                                code: WE_0002,
                                line: t.line,
                                column: t.col,
                                message: format!("`{} {name}` holds handle `{target}`; WebKit rejects handle types in `let`/`var`", text(&t)),
                                hint: format!("use `{target}` directly instead of `{name}`"),
                                auto_fixable: false,
                            });
                        }
                        None => {}
                    }
                }
                if handled {
                    continue;
                }
                if !scopes.is_empty() {
                    pending = Some((name, scopes.len()));
                }
                // Skip the declared name itself; keep scanning the initializer.
                i = j + 1;
                continue;
            }
            Kind::Ident => {
                // A use. Skip member access `a.name`.
                if !is_p(i.wrapping_sub(1), b'.') {
                    let name = text(&t);
                    for s in scopes.iter().rev() {
                        match s.get(name) {
                            Some(Binding::Alias(target)) => {
                                out.edits.push(Edit { start: t.start, end: t.end, text: target.clone() });
                                break;
                            }
                            Some(_) => break,
                            None => {}
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.edits.sort_by_key(|e| e.start);
    out
}
