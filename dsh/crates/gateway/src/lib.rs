//! Privacy gateway and spending limits for DSH.
//!
//! **Privacy (Lite).** Before a prompt goes to a cloud provider, DSH replaces
//! personal data with placeholders such as `[EMAIL_1]`. The same value always
//! gets the same placeholder within a request, so the model can still refer to
//! it, and DSH puts the originals back into the answer (and into the agent's
//! tool calls) before the browser sees it. The model never sees the originals.
//!
//! Lite works with patterns, so it catches structured data well (emails,
//! phone, ID and card numbers, IBANs, IP addresses, keys and tokens) but only
//! catches names when they follow a title or a label ("Dr Ali Khan",
//! "Name: Sara Ahmed") or are in the user's own list of private words.
//! A Standard level with a small detection model is planned.
//!
//! **Limits.** [`UsageBook`] keeps tokens spent per day and provider;
//! [`DailyCap`] is the hard stop.

// `% n == 0` kept over `is_multiple_of` so older toolchains still build DSH.
#![allow(clippy::manual_is_multiple_of)]

use dsh_protocol::{Removed, Spend};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Private,
    Secret,
    Email,
    Iban,
    IdNumber,
    Card,
    Phone,
    Ip,
    Name,
}

impl Kind {
    fn id(self) -> &'static str {
        match self {
            Kind::Private => "private",
            Kind::Secret => "secret",
            Kind::Email => "email",
            Kind::Iban => "iban",
            Kind::IdNumber => "id_number",
            Kind::Card => "card",
            Kind::Phone => "phone",
            Kind::Ip => "ip",
            Kind::Name => "name",
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Kind::Private => "PRIVATE",
            Kind::Secret => "SECRET",
            Kind::Email => "EMAIL",
            Kind::Iban => "IBAN",
            Kind::IdNumber => "ID",
            Kind::Card => "CARD",
            Kind::Phone => "PHONE",
            Kind::Ip => "IP",
            Kind::Name => "NAME",
        }
    }
}

struct Detector {
    kind: Kind,
    re: Regex,
    /// Use capture group 1 instead of the whole match.
    group: bool,
    check: fn(&str) -> bool,
}

fn always(_: &str) -> bool {
    true
}

fn digits(s: &str) -> usize {
    s.bytes().filter(u8::is_ascii_digit).count()
}

fn luhn(s: &str) -> bool {
    let d: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&d.len()) || d.iter().all(|&x| x == d[0]) {
        return false;
    }
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            if i % 2 == 1 {
                let y = x * 2;
                if y > 9 {
                    y - 9
                } else {
                    y
                }
            } else {
                x
            }
        })
        .sum();
    sum % 10 == 0
}

fn iban_ok(s: &str) -> bool {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if !(15..=34).contains(&s.len()) {
        return false;
    }
    let rearranged = format!("{}{}", &s[4..], &s[..4]);
    let mut rem: u32 = 0;
    for c in rearranged.chars() {
        let v = match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A'..='Z' => c as u32 - 'A' as u32 + 10,
            _ => return false,
        };
        rem = if v >= 10 {
            (rem * 100 + v) % 97
        } else {
            (rem * 10 + v) % 97
        };
    }
    rem == 1
}

fn phone_ok(s: &str) -> bool {
    (9..=15).contains(&digits(s))
}

fn ip_ok(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            p.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
                && (p.len() == 1 || !p.starts_with('0'))
        })
        && !s.starts_with("127.")
        && s != "0.0.0.0"
}

fn detectors() -> &'static [Detector] {
    static D: OnceLock<Vec<Detector>> = OnceLock::new();
    D.get_or_init(|| {
        let d = |kind, pat: &str, group, check: fn(&str) -> bool| Detector {
            kind,
            re: Regex::new(pat).expect("valid pattern"),
            group,
            check,
        };
        vec![
            d(Kind::Secret, r"\b(?:sk-(?:ant-|proj-|or-v1-)?[A-Za-z0-9_-]{16,}|ghp_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{20,}|AKIA[0-9A-Z]{16}|xox[abprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{35}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,})", false, always),
            d(Kind::Secret, r"(?i:\bbearer\s+)([A-Za-z0-9._~+/=-]{20,})", true, always),
            d(Kind::Secret, r#"(?i:\b(?:api[_-]?key|access[_-]?token|secret|password|passwd|pwd)\s*[:=]\s*["']?)([^\s"',;]{6,})"#, true, always),
            d(Kind::Email, r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b", false, always),
            d(Kind::Iban, r"\b[A-Z]{2}\d{2}(?: ?[A-Z0-9]){11,30}\b", false, iban_ok),
            // Pakistani CNIC, then US SSN.
            d(Kind::IdNumber, r"\b\d{5}-\d{7}-\d\b", false, always),
            d(Kind::IdNumber, r"\b\d{3}-\d{2}-\d{4}\b", false, always),
            d(Kind::Card, r"\b\d(?:[ -]?\d){12,18}\b", false, luhn),
            d(Kind::Phone, r"\+\d[\d .()-]{7,20}\d", false, phone_ok),
            d(Kind::Phone, r"\b0\d{2,4}[ -]?\d{3,4}[ -]?\d{3,5}\b", false, phone_ok),
            d(Kind::Phone, r"\(\d{3}\) ?\d{3}[ -]\d{4}\b", false, phone_ok),
            d(Kind::Phone, r"\b\d{3}[-.]\d{3}[-.]\d{4}\b", false, phone_ok),
            d(Kind::Ip, r"\b(?:\d{1,3}\.){3}\d{1,3}\b", false, ip_ok),
            d(Kind::Name, r"\b(?:Mr|Mrs|Ms|Miss|Mx|Dr|Prof|Sir|Madam|Mian|Syed|Begum)\.? +([A-Z][a-z]+(?:[ -][A-Z][a-z]+){0,2})", true, always),
            d(Kind::Name, r"(?i:\b(?:name|full name|patient|customer|employee|student|guardian|father's name|contact person)\s*:\s*)([A-Z][a-z]+(?:[ -][A-Z][a-z]+){0,3})", true, always),
            d(Kind::Name, r"(?i:\bmy name is\s+)([A-Z][a-z]+(?: [A-Z][a-z]+){0,2})", true, always),
        ]
    })
}

/// Placeholders the gateway writes, used to put the originals back.
fn placeholder_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"\[(?:PRIVATE|SECRET|EMAIL|IBAN|ID|CARD|PHONE|IP|NAME)_\d{1,4}\]").unwrap()
    })
}

/// Most private words accepted, and their length limits.
pub const MAX_TERMS: usize = 50;
pub const MIN_TERM_CHARS: usize = 3;
pub const MAX_TERM_CHARS: usize = 100;

/// Clean up the user's private words: trimmed, long enough, no duplicates.
pub fn clean_terms(terms: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in terms {
        let t = t.trim();
        let n = t.chars().count();
        if !(MIN_TERM_CHARS..=MAX_TERM_CHARS).contains(&n) {
            continue;
        }
        if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
        if out.len() == MAX_TERMS {
            break;
        }
    }
    out
}

fn mask(kind: Kind, s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    match kind {
        Kind::Email => {
            let (user, domain) = s.split_once('@').unwrap_or((s, ""));
            let first: String = user.chars().take(1).collect();
            format!("{first}•••@{domain}")
        }
        Kind::Card | Kind::Iban | Kind::IdNumber | Kind::Phone => {
            let tail: String = chars
                .iter()
                .filter(|c| c.is_ascii_alphanumeric())
                .rev()
                .take(2)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("•••{tail}")
        }
        Kind::Secret => {
            let head: String = chars.iter().take(3).collect();
            format!("{head}•••")
        }
        _ => {
            let head: String = chars.iter().take(1).collect();
            format!("{head}•••")
        }
    }
}

// ---------------------------------------------------------------------------
// Scrubbing
// ---------------------------------------------------------------------------

/// Removes personal data from one request and remembers what it replaced.
pub struct Scrubber {
    terms: Vec<(String, Regex)>,
    by_value: HashMap<String, String>,
    found: Vec<(Kind, String, String)>, // kind, placeholder, original
    counters: HashMap<&'static str, usize>,
}

impl Scrubber {
    pub fn new(private_terms: &[String]) -> Self {
        let terms = clean_terms(private_terms)
            .into_iter()
            .filter_map(|t| {
                let pat = format!(r"(?i){}", regex::escape(&t));
                Regex::new(&pat).ok().map(|re| (t, re))
            })
            .collect();
        Scrubber {
            terms,
            by_value: HashMap::new(),
            found: Vec::new(),
            counters: HashMap::new(),
        }
    }

    fn placeholder(&mut self, kind: Kind, original: &str) -> String {
        let key = format!("{}\u{0}{}", kind.tag(), original.to_lowercase());
        if let Some(p) = self.by_value.get(&key) {
            return p.clone();
        }
        let n = self.counters.entry(kind.tag()).or_insert(0);
        *n += 1;
        let p = format!("[{}_{}]", kind.tag(), n);
        self.by_value.insert(key, p.clone());
        self.found.push((kind, p.clone(), original.to_string()));
        p
    }

    /// Replace personal data in `text`.
    pub fn scrub(&mut self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        // (start, end, priority, kind)
        let mut spans: Vec<(usize, usize, usize, Kind)> = Vec::new();
        for (t, re) in &self.terms {
            let _ = t;
            for m in re.find_iter(text) {
                spans.push((m.start(), m.end(), 0, Kind::Private));
            }
        }
        for (prio, det) in detectors().iter().enumerate() {
            for caps in det.re.captures_iter(text) {
                let m = if det.group { caps.get(1) } else { caps.get(0) };
                let Some(m) = m else { continue };
                if (det.check)(m.as_str()) {
                    spans.push((m.start(), m.end(), prio + 1, det.kind));
                }
            }
        }
        if spans.is_empty() {
            return text.to_string();
        }
        // Earliest first; at the same start, the higher-priority detector wins.
        spans.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)).then(b.1.cmp(&a.1)));
        let mut chosen: Vec<(usize, usize, Kind)> = Vec::new();
        for (s, e, prio, k) in spans {
            if let Some(last) = chosen.last_mut() {
                if s < last.1 {
                    // Overlap: a user's private word or a higher-priority match keeps its place
                    // unless this one starts at the same spot with higher priority (handled by sort).
                    let _ = prio;
                    continue;
                }
            }
            chosen.push((s, e, k));
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (s, e, k) in chosen {
            out.push_str(&text[at..s]);
            let p = self.placeholder(k, &text[s..e]);
            out.push_str(&p);
            at = e;
        }
        out.push_str(&text[at..]);
        out
    }

    /// Scrub every string in a chat message, except structural fields.
    pub fn scrub_json(&mut self, v: &mut Value) {
        match v {
            Value::String(s) => *s = self.scrub(s),
            Value::Array(a) => a.iter_mut().for_each(|x| self.scrub_json(x)),
            Value::Object(o) => {
                for (k, x) in o.iter_mut() {
                    if !matches!(k.as_str(), "role" | "tool_call_id" | "id" | "type" | "name") {
                        self.scrub_json(x);
                    }
                }
            }
            _ => {}
        }
    }

    /// What was removed, masked for display.
    pub fn removed(&self) -> Vec<Removed> {
        self.found
            .iter()
            .map(|(k, p, o)| Removed {
                kind: k.id().to_string(),
                placeholder: p.clone(),
                preview: mask(*k, o),
            })
            .collect()
    }

    /// Puts the originals back into the model's answer.
    pub fn restorer(&self) -> Restorer {
        Restorer {
            map: self
                .found
                .iter()
                .map(|(_, p, o)| (p.clone(), o.clone()))
                .collect(),
            pending: String::new(),
        }
    }
}

/// Puts originals back into streamed text. A placeholder can be split across
/// two pieces of the stream, so a trailing `[` and what follows it is held
/// back until it is complete.
pub struct Restorer {
    map: HashMap<String, String>,
    pending: String,
}

const HOLD_CHARS: usize = 16;

impl Restorer {
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Restore every complete placeholder in `s`.
    pub fn restore_all(&self, s: &str) -> String {
        if self.map.is_empty() {
            return s.to_string();
        }
        placeholder_re()
            .replace_all(s, |c: &regex::Captures| {
                self.map
                    .get(&c[0])
                    .cloned()
                    .unwrap_or_else(|| c[0].to_string())
            })
            .into_owned()
    }

    /// Feed a piece of the stream; returns the text that is safe to pass on.
    pub fn push(&mut self, piece: &str) -> String {
        if self.map.is_empty() {
            return piece.to_string();
        }
        self.pending.push_str(piece);
        let cut = match self.pending.rfind('[') {
            Some(i)
                if !self.pending[i..].contains(']')
                    && self.pending[i..].chars().count() <= HOLD_CHARS =>
            {
                i
            }
            _ => self.pending.len(),
        };
        let ready: String = self.pending[..cut].to_string();
        self.pending.drain(..cut);
        self.restore_all(&ready)
    }

    /// The rest of the stream, at the end.
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        self.restore_all(&rest)
    }
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// A daily token cap for one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyCap {
    pub limit_tokens: u64,
    pub used_tokens: u64,
}

impl DailyCap {
    /// Whether a request of `tokens` fits under the cap. A hard stop: no overdraft.
    /// A limit of 0 means no cap.
    pub fn allows(&self, tokens: u64) -> bool {
        self.limit_tokens == 0 || self.used_tokens.saturating_add(tokens) <= self.limit_tokens
    }

    /// Tokens left today, or `None` without a cap.
    pub fn remaining(&self) -> Option<u64> {
        (self.limit_tokens > 0).then(|| self.limit_tokens.saturating_sub(self.used_tokens))
    }
}

/// Rough token estimate when a provider does not report use: about 4 characters a token.
pub fn estimate_tokens(chars: usize) -> u64 {
    (chars as u64).div_ceil(4)
}

/// Tokens spent per day (`YYYY-MM-DD`, local time) and provider. Kept for 31 days.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBook {
    #[serde(default)]
    pub days: BTreeMap<String, BTreeMap<String, Spend>>,
}

pub const KEEP_DAYS: usize = 31;

impl UsageBook {
    pub fn spent(&self, day: &str, provider: &str) -> Spend {
        self.days
            .get(day)
            .and_then(|d| d.get(provider))
            .copied()
            .unwrap_or_default()
    }

    pub fn add(&mut self, day: &str, provider: &str, prompt_tokens: u64, completion_tokens: u64) {
        let s = self
            .days
            .entry(day.to_string())
            .or_default()
            .entry(provider.to_string())
            .or_default();
        s.prompt_tokens = s.prompt_tokens.saturating_add(prompt_tokens);
        s.completion_tokens = s.completion_tokens.saturating_add(completion_tokens);
        s.requests += 1;
        while self.days.len() > KEEP_DAYS {
            let first = self.days.keys().next().cloned().unwrap();
            self.days.remove(&first);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scrub(s: &str) -> (String, Vec<Removed>) {
        let mut sc = Scrubber::new(&[]);
        let out = sc.scrub(s);
        (out, sc.removed())
    }

    #[test]
    fn cap_is_a_hard_stop() {
        let cap = DailyCap {
            limit_tokens: 1000,
            used_tokens: 900,
        };
        assert!(cap.allows(100));
        assert!(!cap.allows(101));
        assert_eq!(cap.remaining(), Some(100));
        assert!(DailyCap {
            limit_tokens: 0,
            used_tokens: 5
        }
        .allows(u64::MAX));
    }

    #[test]
    fn removes_structured_data() {
        let (out, removed) = scrub(
            "Mail faisal.g@example.org or call +92 300 1234567 / 021-34567890. \
             CNIC 42101-1234567-1, card 4111 1111 1111 1111, IBAN PK36SCBL0000001123456702, \
             server 172.16.4.165, key sk-abcdefghijklmnopqrstuvwx.",
        );
        for bad in [
            "faisal.g@",
            "300 1234567",
            "34567890",
            "42101-1234567-1",
            "4111 1111",
            "PK36SCBL",
            "172.16.4.165",
            "sk-abcdef",
        ] {
            assert!(!out.contains(bad), "{bad} left in: {out}");
        }
        let kinds: Vec<&str> = removed.iter().map(|r| r.kind.as_str()).collect();
        for k in [
            "email",
            "phone",
            "id_number",
            "card",
            "iban",
            "ip",
            "secret",
        ] {
            assert!(kinds.contains(&k), "{k} missing: {kinds:?}");
        }
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        let text = "Firefox 153.8 was released in 2026 with 1,234 fixes; order #20261202 ships on 2026-12-05 at 10:30.";
        let (out, removed) = scrub(text);
        assert_eq!(out, text);
        assert!(removed.is_empty());
        // A number that fails the Luhn check is not a card.
        assert_eq!(
            scrub("Ref 1234 5678 9012 3456").0,
            "Ref 1234 5678 9012 3456"
        );
    }

    #[test]
    fn names_after_titles_and_labels() {
        let (out, _) = scrub("Dear Dr. Ayesha Siddiqui, the patient: Omar Farooq is ready. My name is Faisal Gillani.");
        assert!(
            !out.contains("Ayesha") && !out.contains("Omar") && !out.contains("Gillani"),
            "{out}"
        );
        assert!(out.contains("Dr. [NAME_1]"));
    }

    #[test]
    fn private_words_are_case_insensitive() {
        let mut sc = Scrubber::new(&["Aga Khan School Karimabad".into(), "ab".into()]);
        let out = sc.scrub("I teach at aga khan school karimabad.");
        assert_eq!(out, "I teach at [PRIVATE_1].");
    }

    #[test]
    fn same_value_same_placeholder() {
        let mut sc = Scrubber::new(&[]);
        let a = sc.scrub("a@b.co and c@d.co");
        let b = sc.scrub("again A@B.co");
        assert_eq!(a, "[EMAIL_1] and [EMAIL_2]");
        assert_eq!(b, "again [EMAIL_1]");
        assert_eq!(sc.removed().len(), 2);
    }

    #[test]
    fn json_messages_keep_their_structure() {
        let mut sc = Scrubber::new(&[]);
        let mut m = json!({"role": "assistant", "tool_calls": [{"id": "call_1", "type": "function",
            "function": {"name": "type_text", "arguments": "{\"n\":3,\"text\":\"me@x.org\"}"}}]});
        sc.scrub_json(&mut m);
        assert_eq!(m["tool_calls"][0]["id"], "call_1");
        assert_eq!(m["tool_calls"][0]["function"]["name"], "type_text");
        let args: Value = serde_json::from_str(
            m["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(args["text"], "[EMAIL_1]");
    }

    #[test]
    fn restores_across_stream_pieces() {
        let mut sc = Scrubber::new(&[]);
        sc.scrub("write to me@x.org");
        let mut r = sc.restorer();
        let mut out = String::new();
        for piece in [
            "Sure, I wrote to [EM",
            "AIL_",
            "1]. Also [not a tag] and [",
            "x",
        ] {
            out.push_str(&r.push(piece));
        }
        out.push_str(&r.finish());
        assert_eq!(out, "Sure, I wrote to me@x.org. Also [not a tag] and [x");
        assert_eq!(
            r.restore_all("{\"text\":\"[EMAIL_1]\"}"),
            "{\"text\":\"me@x.org\"}"
        );
    }

    #[test]
    fn previews_are_masked() {
        let (_, removed) = scrub("faisal@example.org 4111-1111-1111-1111");
        assert_eq!(removed[0].preview, "f•••@example.org");
        assert_eq!(removed[1].preview, "•••11");
    }

    #[test]
    fn usage_book_adds_and_prunes() {
        let mut b = UsageBook::default();
        b.add("2026-12-02", "deepseek", 100, 50);
        b.add("2026-12-02", "deepseek", 10, 5);
        assert_eq!(b.spent("2026-12-02", "deepseek").tokens(), 165);
        assert_eq!(b.spent("2026-12-02", "deepseek").requests, 2);
        for d in 1..=40 {
            b.add(&format!("2027-01-{d:02}"), "x", 1, 1);
        }
        assert_eq!(b.days.len(), KEEP_DAYS);
    }
}
