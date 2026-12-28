//! Finds the one-time code in a verification mail, so the notification can
//! copy it with one click.
//!
//! The mail is read as lines of words. A word (or two groups of digits) that
//! could be a code counts only when the text around it calls it one: "Your
//! login code is 482913", "482913 is your code", or the code on a line of its
//! own below such words. What a number is called decides, never how close it
//! happens to stand: a phone number, a postcode, an order or a promo code in
//! the same mail is left alone.

/// How much of a body is read. The code stands near the top; what follows is
/// the small print.
const BODY_CHARS: usize = 12_000;
const SUBJECT_CHARS: usize = 500;
/// A longer run without a space is no sentence in any language.
const LONGEST_CHUNK: usize = 1_000;

/// The code in a mail: `bodies` are the same text in its different forms
/// (plain, HTML), any of which may be the one that shows it.
pub fn find_code(subject: &str, bodies: &[&str]) -> Option<String> {
    let title = Text::read(subject, SUBJECT_CHARS);
    let about = title.is_about_signing_in();
    let mut best = title.best_code(true);
    for body in bodies {
        let found = Text::read(body, BODY_CHARS).best_code(about);
        if found.as_ref().map(|(score, _)| *score) > best.as_ref().map(|(score, _)| *score) {
            best = found;
        }
    }
    best.map(|(_, code)| code)
}

/// Whether a subject alone reads like a verification mail. Its body is worth
/// reading before those of other mail that came at the same time.
pub fn is_likely(subject: &str) -> bool {
    Text::read(subject, SUBJECT_CHARS).is_about_signing_in()
}

struct Word {
    /// Without the punctuation around it.
    text: String,
    /// `text` in small letters without accents.
    fold: String,
    line: usize,
    /// Ends its sentence or clause: ". ! ? 。".
    ends: bool,
    /// The punctuation right before and after it.
    before: Option<char>,
    after: Option<char>,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// "Code": on its own, for the reader ("your code"), or for signing in.
    Code(Sense),
    /// Speaks of signing in or proving who one is.
    SignIn,
    /// Points at the code: "your", "this", "enter", "following".
    Points,
    /// Names another kind of number: "order", "phone", "invoice".
    Other,
    Plain,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Sense {
    Bare,
    Yours,
    SignIn,
}

struct Text {
    words: Vec<Word>,
}

/// A possible code: words `from..=to`.
struct Candidate {
    from: usize,
    to: usize,
    code: String,
    shape: Shape,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Digits,
    /// Letters and digits, or capitals no word is made of.
    Mixed,
    /// Letters that may as well be a word or a name: "BANKET", "Pixel7a".
    Doubtful,
}

// ---- reading -------------------------------------------------------------

pub fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{ad}' | '\u{34f}' | '\u{61c}')
}

/// Digits of other scripts and full-width forms as ASCII.
pub fn plain_char(c: char) -> char {
    let digit = |zero: u32| char::from_digit(c as u32 - zero, 10).unwrap_or(c);
    match c {
        '\u{660}'..='\u{669}' => digit(0x660),
        '\u{6f0}'..='\u{6f9}' => digit(0x6f0),
        '\u{966}'..='\u{96f}' => digit(0x966),
        '\u{9e6}'..='\u{9ef}' => digit(0x9e6),
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{2010}'..='\u{2012}' => '-',
        _ => c,
    }
}

/// Chinese, Japanese, Korean and Thai write no spaces between a word and a
/// number.
fn is_unspaced(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{e7f}' | '\u{1100}'..='\u{11ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}')
}

fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .map(|c| match c {
            'ə' | 'è' | 'é' | 'ê' | 'ë' | 'ě' | 'ę' | 'ė' => 'e',
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' | 'ă' | 'ạ' => 'a',
            'ì' | 'í' | 'î' | 'ï' | 'ı' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
            'ç' | 'ć' | 'č' => 'c',
            'ğ' => 'g',
            'ş' | 'ś' | 'š' | 'ș' => 's',
            'ñ' | 'ń' | 'ň' => 'n',
            'ł' => 'l',
            'ž' | 'ź' | 'ż' => 'z',
            'ý' => 'y',
            'ř' => 'r',
            'ț' | 'ť' => 't',
            'ё' => 'е',
            _ => c,
        })
        .collect()
}

impl Text {
    fn read(text: &str, limit: usize) -> Text {
        let mut words = Vec::new();
        let chars: Vec<char> = text.chars().filter(|c| !is_invisible(*c)).take(limit).map(plain_char).collect();
        for (line, chars) in chars.split(|c| matches!(c, '\n' | '\r')).enumerate() {
            for chunk in chars.split(|c| c.is_whitespace()).filter(|c| !c.is_empty()) {
                split_chunk(chunk, line, &mut words);
            }
        }
        let mut text = Text { words };
        text.name_words();
        text
    }
}

/// Punctuation that can stand around a word without being part of it. A `#`,
/// a currency sign or a `+` stays: it says what a number is.
fn is_edge(c: char) -> bool {
    !c.is_alphanumeric() && !matches!(c, '#' | '$' | '€' | '£' | '₼' | '₺' | '₽' | '₹' | '¥' | '%' | '+' | '@' | '/' | '&' | '=' | '\\' | '№')
}

/// Where a chunk without spaces falls apart in two, with the length of the
/// mark between the parts: "code:482913", "(code)482913", "PIN-kodunuz",
/// "验证码482913", but not "10:30" or "ABC-123".
fn cut(chunk: &[char]) -> Option<(usize, usize)> {
    (1..chunk.len()).find_map(|i| {
        let (left, right, c) = (&chunk[..i], &chunk[i + 1..], chunk[i]);
        let digits = |part: &[char]| part.iter().any(char::is_ascii_digit);
        match c {
            ':' => !(left[i - 1].is_ascii_digit() && right.first().is_some_and(char::is_ascii_digit)),
            '(' | ')' | '[' | ']' | '=' | '|' | '"' | '“' | '”' | '«' | '»' | '!' | '?' | '、' | '。' | '「' | '」' | '—' | '–' | '•' => true,
            // "482913，请勿", "482913.Do not share".
            ',' | '.' | ';' => right.first().is_some_and(|next| is_unspaced(*next) || (left[i - 1].is_ascii_digit() && next.is_uppercase())),
            '-' => {
                let next = right.split(|c| *c == '-').next().unwrap_or(right);
                let one_kind = next.iter().all(char::is_ascii_digit) || next.iter().all(|c| !c.is_ascii_digit());
                let word = left.iter().chain(next).any(|c| c.is_lowercase());
                i > 1 && word && !digits(left) && one_kind
            }
            _ => {
                let joined = c.is_alphanumeric() && left[i - 1].is_alphanumeric() && is_unspaced(c) != is_unspaced(left[i - 1]);
                return joined.then_some((i, 0));
            }
        }
        .then_some((i, 1))
        .filter(|_| !right.is_empty())
    })
}

fn split_chunk(mut chunk: &[char], line: usize, words: &mut Vec<Word>) {
    let whole = chunk.len() > LONGEST_CHUNK || chunk.contains(&'@') || chunk.windows(3).any(|w| w == [':', '/', '/']);
    while let Some((at, mark)) = cut(chunk).filter(|_| !whole) {
        push_word(&chunk[..at + mark], line, words);
        chunk = &chunk[at + mark..];
    }
    push_word(chunk, line, words);
}

fn push_word(chunk: &[char], line: usize, words: &mut Vec<Word>) {
    let ends = |part: &[char]| part.iter().any(|c| matches!(c, '.' | '!' | '?' | '。'));
    let Some(first) = chunk.iter().position(|c| !is_edge(*c)) else {
        // Punctuation on its own still says what stands before it.
        if let Some(last) = words.last_mut().filter(|w| w.line == line) {
            last.after = chunk.first().copied();
            last.ends |= ends(chunk);
        }
        return;
    };
    let last = chunk.iter().rposition(|c| !is_edge(*c)).unwrap_or(first);
    let text: String = chunk[first..=last].iter().collect();
    let tail = &chunk[last + 1..];
    words.push(Word {
        fold: fold(&text),
        text,
        line,
        ends: ends(tail),
        before: first.checked_sub(1).map(|i| chunk[i]),
        after: tail.first().copied(),
        kind: Kind::Plain,
    });
}

// ---- what the words mean -------------------------------------------------

/// Words that mean nothing but a one-time code.
const SURE: &[&str] = &["otp", "pin", "passcode", "passcodes", "tan", "mtan"];
/// Beginnings of "code" in other scripts, whatever ending follows.
const CODE_STARTS: &[&str] = &["код", "κωδικ", "קוד", "الرمز", "رمز", "کد", "კოდ", "कोड", "কোড"];
/// Written without spaces, so found anywhere in a run.
const CODE_INSIDE: &[&str] = &[
    "验证码", "驗證碼", "校验码", "校驗碼", "认证码", "認證碼", "动态码", "確認碼", "コード", "確認番号", "認証番号", "暗証番号", "인증번호", "인증코드", "코드", "확인번호", "รหัส",
];
const CODE_ENDS: &[&str] = &["code", "codes", "kode", "koden", "kod", "koodi"];
/// Words that end like "code" and are something else.
const NOT_CODES: &[&str] = &[
    "barcode", "qrcode", "postcode", "zipcode", "unicode", "promocode", "gutscheincode", "rabattcode", "aktionscode", "barkod", "karekod", "promokod",
    "opencode", "vscode", "xcode", "leetcode", "bytecode", "encode", "decode", "geocode", "subcode", "nocode", "lowcode", "claudecode",
];
/// Next to "code", before or after it, these make it another kind of code.
const OTHER_CODES: &[&str] = &[
    "promo", "promotional", "promotion", "discount", "coupon", "voucher", "gift", "referral", "invite", "invitation", "zip", "postal", "post", "area",
    "country", "dial", "dialling", "dialing", "error", "status", "source", "qr", "bar", "order", "booking", "reservation", "tracking", "product", "item",
    "dress", "vat", "tax", "swift", "bic", "iban", "sort", "branch", "open", "studio", "vs", "claude", "roo", "kilo", "review", "reviews", "reviewer",
    "owner", "owners", "base", "quality", "execution", "snippet", "editor", "conduct", "backup", "yedek", "ehtiyat", "kampanya", "indirim", "endirim", "kupon",
    "hediye", "hediyye", "davet", "devet", "posta", "poct", "hata", "xeta", "sehv", "sifaris", "siparis", "urun", "mehsul", "referans", "промо", "ошибки", "почтовый",
    "резервный", "резервные",
];
const SIGN_IN_STARTS: &[&str] = &[
    "verif", "confirm", "authent", "authoriz", "authoris", "identi", "secur", "login", "logon", "signin", "signup", "2fa", "mfa", "activat", "dogrula", "onay",
    "tesdiq", "giris", "guvenlik", "tehlukesizlik", "aktivasyon", "aktivles", "qeydiyyat", "kayit", "вход", "войти", "подтвер", "безопас", "провер", "авториз",
    "регистрац", "bestatig", "anmeld", "sicherheit", "connexion", "conexion", "acces", "bekraft", "inlogg", "innlogg", "uwierzyt", "logowan", "weryfik", "bezpiecz",
    "potvrz", "overen", "registr", "recover", "reset", "one-time", "onetime",
];
const POINTS: &[&str] = &[
    "your", "this", "following", "below", "enter", "use", "using", "one", "single", "temporary", "unique", "digit", "here", "bu", "asagidaki", "asagidaki", "sizin",
    "istifade", "kullan", "kullanin", "tek", "birdefelik", "reqemli", "haneli", "basamakli", "ваш", "вашу", "этот", "следующий", "используйте", "введите",
    "одноразовый", "ihr", "ihren", "dein", "deinen", "votre", "tu", "su", "il", "tuo", "seu", "twoj", "je", "din", "uw", "kodunuz", "kodun", "kodunuzu",
];
/// Names of other numbers, right before one.
const OTHER_NUMBERS: &[&str] = &[
    "order", "orders", "ticket", "case", "invoice", "receipt", "ref", "reference", "issue", "tel", "phone", "mobile", "fax", "account", "id", "no", "nr", "number", "build",
    "version", "port", "ip", "since", "card", "ending", "transaction", "payment", "booking", "reservation", "tracking", "sifaris", "siparis", "faktura", "fatura", "telefon",
    "hesab", "hesap", "nomre", "nomresi", "numara", "numarasi", "bilet", "muraciet", "заказ", "заказа", "счет", "номер", "телефон", "bestellung", "commande", "pedido", "ca", "ny",
    "box", "suite", "room", "street", "floor", "cve", "rfc", "commit", "wa",
];
/// What a number counts, right after it.
const UNITS: &[&str] = &[
    "minutes", "minute", "mins", "min", "hours", "hour", "hrs", "days", "day", "seconds", "sec", "ms", "px", "items", "users", "people", "points", "times", "views", "km",
    "kg", "mb", "gb", "kb", "usd", "eur", "azn", "manat", "tl", "try", "rub", "deqiqe", "saat", "gun", "dakika", "минут", "часов", "дней", "street", "avenue", "ave", "road",
];

/// Mail about buying or saving: its codes are for the checkout, its numbers
/// are orders.
const TRADE_STARTS: &[&str] = &[
    "order", "purchas", "shipp", "deliver", "invoice", "receipt", "booking", "reserv", "promo", "discount", "coupon", "voucher", "sale", "save", "saving", "offer", "deal",
    "checkout", "redeem", "sifaris", "siparis", "rezerv", "faktur", "fatura", "endirim", "indirim", "kampan", "kupon", "firsat", "teklif", "odenis", "заказ", "скидк", "промо",
    "купон", "rabatt", "gutschein", "bestell", "commande", "remise", "pedido", "descuento", "sconto",
];

/// "kod", "kodu", "kodunuzu", "kode", but not "kodak" or "kodlama".
fn is_kod(fold: &str) -> bool {
    fold.strip_prefix("kod").is_some_and(|end| {
        ["", "u", "un", "unu", "unuz", "unuzu", "unuzun", "unuzdur", "unuzla", "um", "a", "e", "en", "em", "y", "la", "ini", "ni", "lar", "lari", "ov", "as", "s", "dur"].contains(&end)
    })
}

fn is_code_word(fold: &str) -> bool {
    // "r/ClaudeCode", "example.code" are names.
    if fold.contains(['/', '.', '@', '_']) {
        return false;
    }
    is_kod(fold)
        || matches!(fold, "cod" | "codul" | "codigo" | "codigos" | "codice" | "codici")
        || CODE_STARTS.iter().any(|s| fold.starts_with(s) && fold.chars().count() <= s.chars().count() + 5)
        || CODE_INSIDE.iter().any(|s| fold.contains(s))
        || (CODE_ENDS.iter().any(|s| fold.ends_with(s)) && !NOT_CODES.contains(&fold))
}

impl Text {
    fn name_words(&mut self) {
        for i in 0..self.words.len() {
            let fold = self.words[i].fold.as_str();
            let is = |j: usize, list: &[&str]| self.words.get(j).is_some_and(|w| list.contains(&w.fold.as_str()));
            let near = |j: usize| self.words.get(j).is_some_and(|w| w.line == self.words[i].line);
            self.words[i].kind = if SURE.contains(&fold) {
                Kind::Code(Sense::SignIn)
            } else if is_code_word(fold) {
                let other = (i > 0 && near(i - 1) && !self.words[i - 1].ends && is(i - 1, OTHER_CODES))
                    || (near(i + 1) && !self.words[i].ends && self.words[i].after.is_none() && is(i + 1, OTHER_CODES))
                    || (is(i + 1, &["of"]) && is(i + 2, &["conduct"]));
                if other { Kind::Other } else { Kind::Code(Sense::Bare) }
            } else if SIGN_IN_STARTS.iter().any(|s| fold.starts_with(s))
                || (matches!(fold, "sign" | "signing" | "log" | "logging" | "logged") && is(i + 1, &["in", "into", "on", "up"]))
            {
                Kind::SignIn
            } else if POINTS.contains(&fold) {
                Kind::Points
            } else if OTHER_NUMBERS.contains(&fold) {
                Kind::Other
            } else {
                Kind::Plain
            };
        }
        // "One-time password", "birdəfəlik şifrə", "одноразовый пароль".
        for i in 1..self.words.len() {
            let once = |fold: &str| matches!(fold, "time" | "single-use" | "temporary" | "birdefelik" | "kullanimlik" | "одноразовый" | "einmal");
            if once(&self.words[i - 1].fold) && ["password", "sifre", "парол", "passwort"].iter().any(|s| self.words[i].fold.starts_with(s)) {
                self.words[i].kind = Kind::Code(Sense::SignIn);
            }
        }
        for i in 0..self.words.len() {
            if self.words[i].kind == Kind::Code(Sense::Bare) {
                self.words[i].kind = Kind::Code(self.sense(i));
            }
        }
    }

    /// What the words next to "code" make of it: "your code", "verification
    /// code", "code to sign in".
    fn sense(&self, i: usize) -> Sense {
        let line = self.words[i].line;
        let around = &self.words[i.saturating_sub(4)..(i + 5).min(self.words.len())];
        let has = |kind: Kind| around.iter().any(|w| w.line.abs_diff(line) <= 1 && w.kind == kind);
        // "Bestätigungscode", "vahvistuskoodi", "驗證碼": all in one word.
        let compound = self.words[i].fold.chars().count() > 9 || CODE_INSIDE.iter().any(|s| self.words[i].fold.contains(s));
        match () {
            _ if compound || has(Kind::SignIn) => Sense::SignIn,
            _ if has(Kind::Points) => Sense::Yours,
            _ => Sense::Bare,
        }
    }

    fn is_about_signing_in(&self) -> bool {
        let trade = self.words.iter().any(Word::is_trade);
        self.words.iter().any(|w| match w.kind {
            Kind::Code(sense) => sense > Sense::Bare || !trade,
            Kind::SignIn => !trade,
            _ => false,
        })
    }
}

impl Word {
    /// Names of shops ("booking.com") say nothing.
    fn is_trade(&self) -> bool {
        !self.text.contains('.') && TRADE_STARTS.iter().any(|s| self.fold.starts_with(s))
    }
}

// ---- candidates ----------------------------------------------------------

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Not a year, and neither "000000" nor "123456" from a picture of a form.
fn is_code_number(digits: &str) -> bool {
    (4..=8).contains(&digits.len()) && !(digits.len() == 4 && matches!(&digits[..2], "19" | "20"))
}

/// What a token with letters could be, if anything.
fn letters_shape(text: &str) -> Option<Shape> {
    let compact = text.replacen('-', "", 1);
    let count = |is: fn(&u8) -> bool| compact.bytes().filter(is).count();
    let (digits, capitals, small) = (count(u8::is_ascii_digit), count(u8::is_ascii_uppercase), count(u8::is_ascii_lowercase));
    let halves = !text.contains('-') || text.split('-').all(|part| part.len() >= 3);
    if compact.len() != digits + capitals + small || !(5..=10).contains(&compact.len()) || !halves || capitals + small == 0 {
        return None;
    }
    let word = !compact.contains(|c: char| c.is_ascii_digit()) && compact.contains(['A', 'E', 'I', 'O', 'U']);
    // "reader07", "SAVE20", "abcd1x": how names and coupons are made.
    let named = (digits > 0 && text.trim_end_matches(|c: char| c.is_ascii_digit()).bytes().all(|b| b.is_ascii_alphabetic())) || (capitals == 0 && digits == 1);
    match (digits, capitals, small) {
        _ if named => Some(Shape::Doubtful),
        (0, _, 0) if !word => Some(Shape::Mixed),
        (0, 6..=8, 0) => Some(Shape::Doubtful),
        (0, ..) => None,
        (_, 0, _) | (_, _, 0) => Some(Shape::Mixed),
        _ => Some(Shape::Doubtful),
    }
}

impl Text {
    fn candidates(&self) -> Vec<Candidate> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.words.len() {
            let found = self.spread(i).or_else(|| self.grouped(i)).or_else(|| self.single(i));
            i = found.as_ref().map_or(i, |c| c.to) + 1;
            out.extend(found);
        }
        out
    }

    /// "4 8 3 9 2 0": a cell or a line for each character. Characters that
    /// count up are a scale to rate something on.
    fn spread(&self, from: usize) -> Option<Candidate> {
        let one = |w: &Word| w.text.len() == 1 && (w.text.as_bytes()[0].is_ascii_digit() || w.text.as_bytes()[0].is_ascii_uppercase());
        let words = &self.words[from..];
        // All on one line, or each on its own.
        let in_line = words.get(1).is_some_and(|w| w.line == words[0].line);
        let follows = |(i, w): &(usize, &Word)| {
            let step = w.line - words[i.saturating_sub(1)].line;
            one(w) && (*i == 0 || if in_line { step == 0 } else { (1..=2).contains(&step) })
        };
        let run: Vec<&Word> = words.iter().enumerate().take_while(follows).map(|(_, w)| w).take(11).collect();
        let code: String = run.iter().map(|w| w.text.as_str()).collect();
        let digits = code.bytes().filter(u8::is_ascii_digit).count();
        let scale = code.as_bytes().windows(2).all(|d| d[1] == d[0] + 1);
        if !(4..=8).contains(&code.len()) || digits * 2 < code.len() || scale {
            return None;
        }
        let shape = if digits == code.len() { Shape::Digits } else { Shape::Mixed };
        Some(Candidate { from, to: from + code.len() - 1, code, shape })
    }

    /// "482 913", "1234 5678": two groups of the same size. More numbers in a
    /// row are a phone or a card.
    fn grouped(&self, from: usize) -> Option<Candidate> {
        let first = &self.words[from];
        let number = |w: &&Word| w.line == first.line && all_digits(&w.text);
        if self.words[..from].last().as_ref().is_some_and(|w| number(w) && w.text.len() > 1 && w.after.is_none()) {
            return None;
        }
        let run: Vec<&Word> = self.words[from..].iter().take_while(number).take(4).collect();
        let (a, b) = (run.first()?, run.get(1)?);
        let fits = a.text.len() == b.text.len() && (3..=4).contains(&a.text.len()) && a.after.is_none() && b.before.is_none();
        let more = run.len() == 4 || run.get(2).is_some_and(|c| c.text.len() == b.text.len() && b.after.is_none());
        (fits && !more).then(|| Candidate { from, to: from + 1, code: format!("{}{}", a.text, b.text), shape: Shape::Digits })
    }

    fn single(&self, from: usize) -> Option<Candidate> {
        let text = self.words[from].text.as_str();
        // "G-482913": the letter is on the page already.
        let digits = text.strip_prefix("G-").or(text.strip_prefix("FB-")).filter(|t| all_digits(t)).unwrap_or(text);
        let halves = digits.split_once('-').filter(|(a, b)| all_digits(a) && all_digits(b) && a.len() == b.len() && (3..=4).contains(&a.len()));
        let (code, shape) = if let Some((a, b)) = halves {
            (format!("{a}{b}"), Shape::Digits)
        } else if all_digits(digits) && is_code_number(digits) {
            (digits.to_string(), Shape::Digits)
        } else {
            (text.to_string(), letters_shape(text)?)
        };
        Some(Candidate { from, to: from, code, shape })
    }
}

// ---- judging -------------------------------------------------------------

impl Text {
    /// The code this text gives, with how sure that is.
    fn best_code(&self, about_signing_in: bool) -> Option<(i32, String)> {
        let mut best: Option<(i32, String)> = None;
        for candidate in self.candidates() {
            if let Some(score) = self.judge(&candidate, about_signing_in)
                && best.as_ref().is_none_or(|(b, _)| score > *b)
            {
                best = Some((score, candidate.code));
            }
        }
        best
    }

    fn judge(&self, c: &Candidate, about: bool) -> Option<i32> {
        let (first, last) = (&self.words[c.from], &self.words[c.to]);
        let previous = c.from.checked_sub(1).map(|i| &self.words[i]);
        let next = self.words.get(c.to + 1);
        let starts_line = previous.is_none_or(|w| w.line < first.line);
        let ends_line = next.is_none_or(|w| w.line > last.line);
        let alone = starts_line && ends_line;
        // "Order 482913", also with the label on its own line above;
        // "482913 items".
        let label = previous.is_some_and(|w| w.line == first.line || self.words[..c.from].iter().rev().take(5).filter(|v| v.line == w.line).count() < 5);
        if previous.is_some_and(|w| label && w.kind == Kind::Other && !w.ends)
            || next.is_some_and(|w| w.line == last.line && last.after.is_none() && UNITS.contains(&w.fold.as_str()))
        {
            return None;
        }

        // Letters and digits near talk of buying are a coupon.
        let near = &self.words[c.from.saturating_sub(40)..(c.to + 40).min(self.words.len())];
        let coupon = c.shape != Shape::Digits && near.iter().any(Word::is_trade);
        let weight = |sense: Sense| match sense {
            Sense::SignIn => 6,
            _ if coupon => -20,
            Sense::Yours => 5,
            Sense::Bare => 0,
        };

        // The nearest word for "code" before it, and after it.
        let mut score = None;
        let mut ends = 0;
        for (d, w) in self.words[..c.from].iter().rev().enumerate().take(60) {
            ends += usize::from(w.ends);
            let blank = first.line - w.line;
            if let Kind::Code(sense) = w.kind {
                let introduced = previous.is_some_and(|p| p.after == Some(':'));
                let reach = match (alone, introduced) {
                    (true, _) => 60,
                    (false, true) => 25,
                    (false, false) if ends == 0 && blank <= 1 => 10,
                    (false, false) if starts_line || previous.is_some_and(|p| p.ends) => 14,
                    _ => 0,
                };
                if d < reach {
                    score = Some(10 - (d as i32 / 6) + weight(sense));
                }
                break;
            }
        }
        for (d, w) in self.words[c.to + 1..].iter().enumerate().take(12) {
            if let Kind::Code(sense) = w.kind {
                if (w.line == last.line || (alone && w.line - last.line <= 3)) && !last.ends {
                    score = score.max(Some(10 - d as i32 / 2 + weight(sense)));
                }
                break;
            }
            if w.ends {
                break;
            }
        }
        // No word for "code" at all: "use 482913 to sign in", or a number set
        // apart in a mail about signing in.
        let mut score = score.or_else(|| {
            let to_sign_in = previous.is_some_and(|w| w.kind == Kind::Points)
                && self.words[c.to + 1..].iter().take(8).any(|w| w.line == last.line && w.kind == Kind::SignIn);
            let boxed = c.from < c.to && matches!((first.before, last.after), (Some('['), Some(']')) | (Some('('), Some(')')));
            let set_apart = alone || boxed || previous.is_some_and(|w| w.kind == Kind::SignIn && w.after == Some(':'));
            match () {
                _ if c.shape != Shape::Digits || c.code.len() < 5 => None,
                _ if to_sign_in || (about && boxed) => Some(9),
                _ if about && set_apart => Some(6),
                _ => None,
            }
        })?;
        score += if alone { 6 } else { 0 } + if about { 3 } else { 0 };
        let introduced = previous.is_some_and(|w| w.after == Some(':'));
        if introduced {
            score += 3;
        }
        // "Your code: BANKET", or on the line below "Login code".
        let called = ends_line && (introduced || (alone && previous.is_some_and(|w| w.kind == Kind::Code(Sense::SignIn))));
        score += match (c.shape, c.code.len()) {
            (Shape::Digits, 6) => 3,
            (Shape::Digits, _) => 1,
            (Shape::Mixed, _) => 0,
            (Shape::Doubtful, _) if called => 0,
            (Shape::Doubtful, _) => return None,
        };
        // Letters and digits are a name, a model or a coupon unless the text
        // is sure.
        let needed = if c.shape == Shape::Digits { 12 } else { 17 };
        (score >= needed).then_some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::{find_code, is_likely};

    fn code(subject: &str, body: &str) -> Option<String> {
        find_code(subject, &[body])
    }

    /// Each line is "subject | body | code"; "/" stands for a line break.
    fn check(cases: &str) {
        for case in cases.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let [subject, body, expected] = case.split(" | ").collect::<Vec<_>>()[..] else { panic!("{case}") };
            let found = code(subject, &body.replace(" / ", "\n"));
            assert_eq!(found.as_deref(), Some(expected).filter(|e| *e != "none"), "{case}");
        }
    }

    #[test]
    fn finds_codes_in_subjects() {
        check(
            "295092 is your NeuroBridge code | - | 295092
            Your Google verification code is 482913 | - | 482913
            Doğrulama kodunuz: 123 456 | - | 123456
            Login code: 7731 | - | 7731
            Your code is 552901. | - | 552901
            GİRİŞ KODU: 123456 | - | 123456
            İnternet bank: Your Code 482913 | - | 482913
            Verification code:482913 | - | 482913
            Kod:4821 | - | 4821
            Your code 551902 15 min | - | 551902
            Your code 1234\u{a0}5678 | - | 12345678
            Your code 12\u{200b}3456 | - | 123456
            Ваш код 4821-9934 | - | 48219934
            Example ID Registration [482 913] | Your verification code is in the subject. | 482913
            G-482913 is your Example verification code | - | 482913
            Your sign-in code (482913) | - | 482913",
        );
    }

    #[test]
    fn keeps_grouped_codes_before_another_number() {
        check(
            "Your code 551 902 15 min | - | 551902
            Kodunuz 123-456 5 dəqiqə | - | 123456
            Your code 1234 5678 9 | - | 12345678
            Your code 15 482913 | - | 482913
            2026\u{a0}482913 is your verification code | - | 482913
            Your pin 1 482 913 | - | 482913",
        );
    }

    #[test]
    fn finds_codes_in_bodies_whatever_the_subject_says() {
        check(
            "Sign in to Example | Hi, / / Use the following one-time passcode to sign in: / / 603 118 / / It expires in 10 minutes. | 603118
            Password recovery | If this was you, your verification code is: / 482913 / Don't share it with others. | 482913
            Your account: access from a new computer | Here is the code you need to access your account: / Request made from Azerbaijan / Login Code / C7X4N / If this wasn't you | C7X4N
            Your account: access from a new device | Here is the code you need to access your account: / Request made from Azerbaijan / Login Code / VKQN4 / If this wasn't you | VKQN4
            Welcome! | To finish, enter this code: 482913. | 482913
            - | Use 482913 to sign in to Example. | 482913
            Finish signing up | Almost there! / 482913 / This code will expire in 10 minutes. | 482913
            Email change request | Please use the code below where prompted: / / 482913 / / Code will expire in 30 minutes. | 482913
            Recovery | This verification code was sent to your email for help getting back into an Example Account: / 482913 / Didn't ask for it? | 482913
            Sign-in from another place | If this was not you, please change your password. / 482913 / Date: 3 August 2026, 12:40 | 482913
            OTP | Təsdiq : 482913 | 482913
            Your account | Your verification code for order 551902 is 7731 | 7731",
        );
    }

    #[test]
    fn reads_codes_in_many_languages() {
        check(
            "Подтверждение учетных данных | Для подтверждения используйте код: 482913. Никому его не сообщайте. | 482913
            Вход | Ваш одноразовый пароль: 482913 | 482913
            Hesab | Salam! Hesabınız üçün təsdiqləmə kodunuz: 482913 | 482913
            Hesab | Birdəfəlik şifrəniz: 482913 | 482913
            Hesabınız | Pinini güncellemek için 482913 kodunu kullanabilirsin. | 482913
            Yeni giriş | Tek kullanımlık kodunuz: 482913 | 482913
            Anmeldung | Ihr Bestätigungscode lautet 482913. | 482913
            Connexion | Votre code de vérification est 482913 | 482913
            Acceso | Tu código de verificación es: 482913 | 482913
            Accesso | Il tuo codice di verifica: 482913 | 482913
            Acesso | Seu código de segurança é 482913 | 482913
            Logowanie | Twój kod weryfikacyjny to 482913 | 482913
            Inloggen | Je verificatiecode is 482913 | 482913
            Inloggning | Din verifieringskod är 482913 | 482913
            Kirjautuminen | Vahvistuskoodi: 482913 | 482913
            Přihlášení | Váš ověřovací kód: 482913 | 482913
            Вхід | Ваш код підтвердження: 482913 | 482913
            Σύνδεση | Ο κωδικός σας είναι 482913 | 482913
            登录 | 您的验证码是482913，请勿泄露。 | 482913
            ログイン | 認証コード：482913 | 482913
            ログイン | 認証コード / ４８２９１３ | 482913
            로그인 | 인증번호는 482913 입니다. | 482913
            تسجيل الدخول | رمز التحقق الخاص بك هو ٤٨٢٩١٣ | 482913",
        );
    }

    #[test]
    fn codes_of_letters_and_digits_need_plain_words() {
        check(
            "Your confirmation code | To verify your account, please use the following code to enable your new device — it will expire in 30 minutes: c4491f That wasn't me! | c4491f
            Your code: AB12CD | - | AB12CD
            Please verify your account | Copy the temporary authentication code into the verification form on our website. 03c060 It expires soon. | 03c060
            Shop.example – W3QKMX is your verification code | - | W3QKMX
            E7G-ZMY Example confirmation code | - | E7G-ZMY
            Your sign-in code | Use this code to sign in: VHKS-27FN / It works once. | VHKS-27FN
            E-posta doğrulama kodun: FWMLVL | - | FWMLVL
            Your code is: BANKET | - | BANKET
            Enable 2fa today | - | none
            a1b2c3 is not near anything | - | none
            Your code for user john_doe2 | - | none
            Login code for john_smith42 | - | none
            Sign in to acme42.com | - | none
            New sign-in on Pixel7a | - | none
            New login to Example from Example on 2201APNFKG | We noticed a new login, user123. | none
            Your code: EXPIRED soon | - | none
            Verification code | The code is sent to F95zone, not to you. | none
            Security alerts | The table in project abcd1x has no login code. | none",
        );
    }

    #[test]
    fn leaves_other_numbers_alone() {
        check(
            "Order #123456 has shipped | - | none
            Your invoice for 2026 | - | none
            Meeting moved to 10:30 for the code review | - | none
            Price drop: now $1299 | - | none
            Release 1.2.3456 notes | - | none
            Shopping list 4521 | - | none
            Call me at +994501234567 | - | none
            Ticket ABC123456 updated | - | none
            Total 1,250.75 code 10.99 | - | none
            Call 050-123-45-67 for login support | - | none
            Call 050 123 45 67 for a login code | - | none
            Login ref 123-456-78 | - | none
            Login ref 1234-56 | - | none
            Login ref 12-482913 | - | none
            Ping timeout on api.example.az: 5000 ms | - | none
            Pink Friday: 2500 items on sale | - | none
            Pinned message in #general from 1234 users | - | none
            Spotify: 4821 new pins | - | none
            SUP-310550: support confirmation | Your ticket is SUP-310550. | none
            Order confirmation - 48291034 | Thank you! / Order number: / 48291034 | none
            Booking confirmed (Order ID: 48291034) | Your booking is confirmed. / 48291034 | none
            Security alert | Example Inc., 1600 Main Street, Springfield, CA 94043 USA | none
            Your code editor news | Example Code, 2 Center, San Francisco CA 94111 | none
            Security update | See https://example.com/alerts?id=482913&code=771204 for more. | none
            Verify your details | Under Tax Code Law No. 1356 of 9 December, submit your ID. | none
            Two-factor codes | Keep your backup codes safe. There were 4821 of them. | none",
        );
    }

    #[test]
    fn leaves_coupons_and_code_talk_alone() {
        check(
            "Re: [example/plugin] Update | Pushed commit 7bec656 to main. Code owners: 12. Your code review: 482913 | none
            Order summary | Promo code COM67 applied, order 551902 | none
            Apply promo code SAVE20 and save | Exclusive offer / Use code: SAVE20 / Enter the promo code above at checkout. | none
            Here's 25% off | Grab the discount before it expires! Use the code NEWYOU25 / Redeem | none
            Endirim kodunuz | Kampaniya bitir! / Endirim kodu: YENI25 | none
            Community digest | r/ExampleCode r/Games / u/someone 5h ago R.I.P / 4821 / upvotes | none",
        );
    }

    #[test]
    fn pin_is_a_word_not_a_prefix() {
        check("Your PIN: 4821 | - | 4821\nPIN-kodunuz 4821 | - | 4821");
        assert!(!is_likely("Pinned message in #general"));
        assert!(!is_likely("Order confirmation"));
        assert!(is_likely("Your sign-in link") && is_likely("Xiaomi Hesabı təsdiqi") && is_likely("Tek kullanımlık kodunuz"));
    }

    #[test]
    fn prefers_the_number_that_is_called_a_code() {
        check(
            "Your verification code | Account 98765432 at 2026. Your verification code is 551 902. | 551902
            Your verification code | Customer 98765432 / Your verification code: / 551902 / Request 11223344 | 551902
            Your security code | Phone ending in 4821. / Security code: 551902 | 551902",
        );
    }

    #[test]
    fn digits_may_have_a_cell_or_a_line_each() {
        check(
            "Your code | Your code is: / 4 8 3 9 2 0 / Thanks | 483920
            Your code | Your code is: / 4 / 8 / 3 / 9 / 2 / 0 / Thanks | 483920
            Your code | Your code is: / 4 8 3 - 9 2 0 | 483920
            Your code | Your code is: / 4 8 3 9 2 0 / 5 minutes left | 483920
            Your code | How was it? Rate the code: / 1 2 3 4 5 | none
            Your code | Confirm: 1 2 3 | none",
        );
    }

    #[test]
    fn either_form_of_a_mail_may_show_the_code() {
        assert_eq!(find_code("Your code", &["Open this mail in a browser.", "Your code is 482913"]).as_deref(), Some("482913"));
        assert_eq!(find_code("Your code", &[]), None);
    }

    #[test]
    fn hostile_text_is_read_quickly() {
        let started = std::time::Instant::now();
        for text in ["code:".repeat(20_000), "a-".repeat(50_000), "AA-".repeat(30_000), "1 ".repeat(50_000), "code 482913 ".repeat(9_000), ":".repeat(100_000)] {
            code(&text, &text);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(3), "{:?}", started.elapsed());
    }
}
