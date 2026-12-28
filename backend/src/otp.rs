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
    let title = Text::read(subject, SUBJECT_CHARS, Deal::None);
    let (about, deal) = (title.about(), title.deal());
    // A number the subject only mentions is worth less than any in the text.
    let mut best = title.best_code(About::Code).map(|(score, code)| (if title.states(&code) { score } else { 0 }, code));
    for body in bodies {
        let found = Text::read(body, BODY_CHARS, deal).best_code(about);
        if found.as_ref().map(|(score, _)| *score) > best.as_ref().map(|(score, _)| *score) {
            best = found;
        }
    }
    best.map(|(_, code)| code)
}

/// The code a subject states outright ("482913 is your code"), so that the
/// body need not be waited for. Another number in it may only say what the
/// code is for ("Your login code for server 5512").
pub fn stated_code(subject: &str) -> Option<String> {
    let title = Text::read(subject, SUBJECT_CHARS, Deal::None);
    title.best_code(About::Code).map(|(_, code)| code).filter(|code| title.states(code))
}

/// Whether a subject alone reads like a verification mail. Its body is worth
/// reading before those of other mail that came at the same time.
pub fn is_likely(subject: &str) -> bool {
    Text::read(subject, SUBJECT_CHARS, Deal::None).about() != About::Else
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
    /// Another kind of code: "promo code", "Produktcode".
    OtherCode,
    Plain,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Sense {
    Bare,
    Yours,
    SignIn,
}

/// What a subject says its mail is about.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum About {
    Else,
    SigningIn,
    /// "Your login code": the text need not call it one again.
    Code,
}

/// Whether it is about buying, or a payment or booking already made: there
/// the code that "confirms" is the bank's or the airline's.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Deal {
    None,
    Sale,
    Done,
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
        // The Chinese comma parts a number from the next one.
        '\u{ff0c}' => '、',
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{2010}'..='\u{2013}' => '-',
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
    /// deal: what the subject is about.
    fn read(text: &str, limit: usize, deal: Deal) -> Text {
        let mut words = Vec::new();
        let chars: Vec<char> = text.chars().filter(|c| !is_invisible(*c)).take(limit).map(plain_char).collect();
        for (line, chars) in chars.split(|c| matches!(c, '\n' | '\r')).enumerate() {
            // Quoted: an earlier mail, with an earlier code. ">>>482913<<<" is
            // only decorated.
            if chars.first() == Some(&'>') && !chars.contains(&'<') {
                continue;
            }
            for chunk in chars.split(|c| c.is_whitespace()).filter(|c| !c.is_empty()) {
                split_chunk(chunk, line, &mut words);
            }
        }
        let mut text = Text { words };
        let done = text.words.iter().any(|w| DONE_INSIDE.contains(&w.fold.as_str()));
        text.name_words(if done { Deal::Done } else { deal });
        text
    }
}

/// Punctuation that can stand around a word without being part of it. A `#`,
/// a currency sign or a `+` stays: it says what a number is.
fn is_edge(c: char) -> bool {
    !c.is_alphanumeric() && !matches!(c, '#' | '$' | '€' | '£' | '₼' | '₺' | '₽' | '₹' | '¥' | '%' | '+' | '@' | '/' | '&' | '\\' | '№')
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
            '(' | ')' | '[' | ']' | '=' | '|' | '"' | '“' | '”' | '«' | '»' | '!' | '?' | '、' | '。' | '「' | '」' | '【' | '】' | '—' | '–' | '•' => true,
            // "482913.Do not share", "482913,valid for".
            ',' | '.' | ';' => right.first().is_some_and(|next| {
                // "482913,5分钟内有效": what follows counts something.
                let counted = c == ',' && left.len() >= 4 && right.iter().find(|c| !c.is_ascii_digit()).is_some_and(|c| is_unspaced(*c));
                is_unspaced(*next) || counted || (left[i - 1].is_ascii_digit() && (next.is_uppercase() || (c == ',' && next.is_alphabetic())))
            }),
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
const SURE: &[&str] = &["otp", "pin", "passcode", "passcodes", "mtan", "ओटीपी"];
/// The same, written without spaces, so found anywhere in a run.
const SURE_INSIDE: &[&str] = &[
    "验证码", "驗證碼", "校验码", "校驗碼", "认证码", "認證碼", "动态码", "動態碼", "确认码", "確認碼", "安全码", "安全碼", "验证代码", "驗證代碼", "安全代码", "安全代碼", "一次性代码", "一次性代碼", "使用代碼", "登录码", "登入碼", "短信码",
    "动态密码", "動態密碼", "一次性密码", "一次性密碼", "確認番号", "認証番号", "暗証番号", "ワンタイムパス", "인증번호", "확인번호", "보안번호", "일회용비밀번호",
];
/// "Code" of any kind there. The word right before it, or after it in Thai,
/// tells which.
const CODE_INSIDE: &[&str] = &["コード", "코드", "รหัส"];
const SIGN_IN_INSIDE: &[&str] = &[
    "登录", "登入", "登錄", "验证", "驗證", "認証", "確認", "セキュリティ", "ログイン", "サインイン", "ワンタイム", "本人", "パス", "로그인", "인증", "확인", "보안", "일회용", "ยืนยัน", "ความปลอดภัย",
    "เข้าสู่ระบบ",
];
const TRADE_INSIDE: &[&str] = &[
    "商品", "製品", "クーポン", "割引", "注文", "プロモ", "プロモーション", "郵便", "予約", "招待", "キャンペーン", "ギフト", "紹介", "订单", "优惠", "상품", "제품", "쿠폰", "할인", "주문",
    "우편", "예약", "초대", "프로모션", "배송", "สินค้า", "ส่วนลด", "คูปอง", "ไปรษณีย์", "คำสั่งซื้อ",
];
/// Beginnings of "code" in other scripts, whatever ending follows.
const CODE_STARTS: &[&str] = &["код", "κωδικ", "קוד", "הקוד", "الرمز", "رمز", "كود", "الكود", "کد", "کوڈ", "კოდ", "կոդ", "कोड", "কোড"];
const CODE_ENDS: &[&str] = &["code", "codes", "kode", "koden", "kod", "koodi", "koodisi", "kood"];
/// Words that end like "code" and are something else.
const NOT_CODES: &[&str] = &[
    "unicode", "opencode", "vscode", "xcode", "leetcode", "bytecode", "encode", "decode", "geocode", "subcode", "nocode", "lowcode", "claudecode", "adgangskode", "adgangskoden",
];
/// What such a word begins with when it is a code to sign in with:
/// "Bestätigungscode", "vahvistuskoodi", "engangskode".
const SIGN_IN_HEADS: &[&str] = &[
    "verif", "bestatig", "sicherheit", "zugang", "zugriff", "anmeld", "einmal", "login", "signin", "sms", "vahvist", "kirjaut", "turva", "kertakay", "toegang", "beveilig", "bevestig",
    "inlog", "innlog", "aktiv", "activat", "engang", "sakerhet", "sikkerhe", "bekraft", "bekreft", "godkend", "auth", "autent", "freischalt", "pruf", "kinnitus", "ellenorz", "mail",
];
/// And when it is another code: "Kortingscode", "Produktcode", "postnummer".
const OTHER_HEADS: &[&str] = &[
    "korting", "rabat", "alennus", "vorteil", "produ", "track", "kunde", "klant", "client", "artikel", "article", "aktion", "actie", "kampan", "kampagn", "sporing", "sendung", "paket",
    "geschenk", "cadeau", "gave", "vare", "vara", "tilbud", "erbjud", "buchung", "reservier", "boeking", "einladung", "uitnod", "fehler", "fejl", "virhe", "farb", "color", "colour",
    "quell", "source", "lander", "land", "post", "zip", "bar", "qr", "kare", "strich", "strek", "mitglied", "medlem", "spar", "willkommen", "welkom", "empfehl", "freund", "zakaz",
];
/// Next to "code", before or after it, these make it another kind of code.
const OTHER_CODES: &[&str] = &[
    "promo", "promotional", "promotion", "discount", "coupon", "voucher", "gift", "referral", "invite", "invitation", "zip", "postal", "post", "area", "welcome", "reward", "rewards",
    "loyalty", "bonus", "country", "dial", "dialling", "dialing", "error", "status", "source", "qr", "bar", "order", "booking", "reservation", "tracking", "product", "item", "customer",
    "client", "member", "membership", "store", "shop", "class", "meeting", "event", "team", "company", "model", "serial", "color", "colour",
    "dress", "vat", "tax", "swift", "bic", "iban", "sort", "branch", "open", "studio", "vs", "claude", "roo", "kilo", "review", "reviews", "reviewer",
    "owner", "owners", "base", "quality", "execution", "snippet", "editor", "conduct", "backup", "yedek", "ehtiyat", "kampanya", "indirim", "endirim", "kupon",
    "hediye", "hediyye", "davet", "devet", "posta", "poct", "hata", "xeta", "sehv", "sifaris", "siparis", "urun", "mehsul", "referans", "abone", "musteri", "takip", "izleme", "vergi",
    "descuento", "reduction", "sconto", "desconto", "cupom", "cupon", "fiscale", "fiscal", "postale", "pocztowy", "rabatowy", "промо", "ошибки", "почтовый", "поштовий", "индекс",
    "abonent", "abuneci", "cliente", "errore", "erro", "резервный", "резервные", "товара", "товару", "скидки", "знижки", "المنتج", "الخصم", "الطلب", "خصم",
];
const SIGN_IN_STARTS: &[&str] = &[
    "verif", "confirm", "authent", "authoriz", "authoris", "identi", "secur", "login", "logon", "signin", "signup", "2fa", "mfa", "activat", "dogrula", "onay",
    "tesdiq", "tasdiq", "giris", "guvenlik", "tehlukesizlik", "aktivasyon", "aktivles", "qeydiyyat", "kayit", "вход", "войти", "подтвер", "безопас", "провер", "авториз",
    "регистрац", "вхід", "підтвер", "перевір", "автентиф", "bestatig", "anmeld", "anzumeld", "sicherheit", "connexion", "connecter", "conexion", "acces", "acceder", "bekraft", "inlogg", "innlogg", "uwierzyt", "logowan",
    "weryfik", "bezpiecz", "potvrz", "potvrd", "overen", "overov", "ellenorz", "hitelesit", "megerosit", "registr", "recover", "reset", "one-time", "onetime", "masuk", "التحقق", "تأكيد", "التفعيل", "אימות", "האימות", "כניסה", "الدخول",
    "الأمان", "تایید", "ورود", "सत्यापन", "लॉगिन",
];
const POINTS: &[&str] = &[
    "your", "this", "following", "below", "one", "single", "temporary", "unique", "digit", "here", "bu", "asagidaki", "sizin", "tek", "birdefelik", "reqemli",
    "haneli", "basamakli", "ваш", "вашу", "этот", "следующий", "одноразовый", "одноразовий", "ihr", "ihren", "diesen", "diese", "dieser", "questo", "este", "ce", "dein", "deinen", "votre", "tu", "su", "il", "tuo", "seu", "twoj", "je", "din", "uw", "vas", "kodunuz", "kodun", "kodunuzu", "anda", "kamu", "iyong", "tavs", "jusu",
    "teie", "sinu", "juaj", "tvoj", "tvuj", "vase", "שלך",
];
/// What the reader is to do with it: "use 482913 to sign in".
const ENTER: &[&str] = &[
    "enter", "use", "using", "type", "istifade", "kullan", "kullanin", "используйте", "введите", "inserisci", "digita", "usa", "introduce", "introduzca", "ingresa", "ingrese",
    "utiliza", "utilice", "saisissez", "entrez", "utilisez", "digite", "insira", "wpisz", "uzyj", "voer", "gebruik", "indtast", "ange", "zadejte", "verwenden", "geben", "nutzen", "gunakan", "masukkan",
];
/// These say nothing about which code it is.
const ARTICLES: &[&str] = &[
    "the", "a", "an", "new", "that", "is", "and", "with", "of", "le", "la", "l", "el", "il", "lo", "o", "un", "uma", "der", "den", "die", "das", "ein", "einen", "de", "het", "en",
    "ve", "yeni", "и", "новый", "sms", "for", "to", "ucun", "icin", "pour", "para", "per", "fur", "для",
];
/// Names of other numbers, right before one.
const OTHER_NUMBERS: &[&str] = &[
    "order", "orders", "ticket", "case", "invoice", "receipt", "ref", "reference", "issue", "tel", "phone", "mobile", "fax", "account", "acc", "acct", "id", "no", "nr", "number", "numero",
    "build", "version", "port", "ip", "since", "card", "ending", "transaction", "payment", "booking", "reservation", "tracking", "sifaris", "siparis", "faktura", "fatura", "telefon",
    "hesab", "hesap", "nomre", "nomresi", "numara", "numarasi", "bilet", "muraciet", "kart", "karta", "заказ", "заказа", "счет", "номер", "телефон", "bestellung", "commande", "pedido", "ca",
    "ny", "box", "suite", "room", "street", "floor", "cve", "rfc", "commit", "wa", "rs", "inr", "usd", "eur", "azn", "gbp", "rub", "try", "pln", "total", "amount", "№", "#",
];
/// What a number counts, right after it.
const UNITS: &[&str] = &[
    "minutes", "minute", "mins", "min", "hours", "hour", "hrs", "days", "day", "seconds", "sec", "ms", "px", "items", "users", "people", "points", "times", "views", "km",
    "kg", "mb", "gb", "kb", "usd", "eur", "azn", "manat", "manata", "manatdan", "tl", "try", "rub", "deqiqe", "saat", "gun", "dakika", "bytes", "lines", "rows", "минут", "часов", "дней", "street", "avenue", "ave", "road",
];
/// The number of a video call, before its passcode.
const CALLS: &[&str] = &[
    "meeting", "webinar", "conference", "iclas", "toplanti", "reunion", "riunione", "reuniao", "spotkani", "конференц", "vergadering", "besprech", "会议", "會議", "会議", "회의",
];
/// A subject about something paid or booked.
const DONE_STARTS: &[&str] = &[
    "receipt", "received", "qebz", "ugurl", "basaril", "квитанц", "чек", "оплачен", "получен", "успешн", "dekont", "recib", "quittung", "ricevut", "flight", "ucus", "reys", "рейс", "vuelo",
    "itinerary", "trip", "boarding", "hotel", "otel", "билет", "bilet",
];
/// The same, anywhere in the text.
const DONE_INSIDE: &[&str] = &["rrn", "provizyon", "itinerary", "ugurludur"];
/// "Confirmation code", which either kind of mail has.
const CONFIRMS: &[&str] = &["confirm", "conferm", "authoriz", "authoris", "auth", "avtoriz", "авториз", "tesdiq", "onay", "подтвер"];
/// These end in a dot that ends no sentence.
const SHORT: &[&str] = &["inc", "ltd", "llc", "co", "corp", "dr", "mr", "mrs", "ms", "st", "approx", "nr", "no", "ул", "тел"];
/// "Ending in 4417": a phone or a card.
const ENDINGS: &[&str] = &["ending", "ends", "termin", "endet", "endend", "заканч", "закінч", "eindig", "biten"];

/// "The code is": what follows is the code.
const IS: &[&str] = &["is", "are", "lautet", "ist", "est", "es", "e", "jest", "ar", "er", "este", "это"];

/// Mail about buying or saving: its codes are for the checkout, its numbers
/// are orders.
const TRADE_STARTS: &[&str] = &[
    "order", "purchas", "shipp", "deliver", "invoice", "receipt", "booking", "reserv", "promo", "discount", "coupon", "voucher", "sale", "save", "saving", "offer", "deal",
    "checkout", "redeem", "sifaris", "siparis", "rezerv", "faktur", "fatura", "endirim", "indirim", "kampan", "kupon", "firsat", "teklif", "odenis", "заказ", "скидк", "промо",
    "купон", "товар", "замовлен", "знижк", "rabat", "gutschein", "bestell", "commande", "remise", "pedido", "descuento", "desconto", "sconto", "ordine", "prodott", "produkt", "produit",
    "producto", "produto", "zamowien", "zakup", "korting", "alennus", "طلب", "منتج", "خصم",
];
/// Around letters that may be a word, these too say that it is a coupon.
const SALE_WORDS: &[&str] = &["off", "welcome", "shop", "shopping", "gift", "free", "store", "willkommen", "bienvenue", "bienvenido", "benvenuto", "hediye", "hediyye", "xos", "hosgeldin", "подарок"];

/// A password that is good for one time is a code by another name.
const PASSWORDS: &[&str] = &[
    "password", "passwort", "kennwort", "sifre", "parol", "парол", "contrasena", "passe", "senha", "haslo", "hasla", "wachtwoord", "losenord", "passord", "salasana", "clave", "jelszo", "heslo",
    "المرور", "비밀번호",
];
const ONCE: &[&str] = &[
    "one-time", "onetime", "single-use", "temporary", "birdefelik", "kullanimlik", "seferlik", "одноразов", "временн", "einmal", "usage", "uso", "unico", "unica", "jednorazow", "jednoraz", "eenmalig",
    "engang", "monouso", "temporane", "provisoire", "tymczasow", "temporal", "kertakay", "egyszer", "لمرة", "일회용",
];

/// "kod", "kodu", "kodunuzu", "kode", but not "kodak" or "kodlama".
fn is_kod(fold: &str) -> bool {
    fold.strip_prefix("kod").is_some_and(|end| {
        [
            "", "u", "un", "unu", "unuz", "unuzu", "unuzun", "unuzdur", "unuzla", "um", "a", "e", "en", "em", "y", "la", "ini", "ni", "lar", "lari", "ov", "as", "s", "dur", "i", "ingiz", "ja", "od", "odat",
        ]
        .contains(&end)
    })
}

fn begins(fold: &str, list: &[&str]) -> bool {
    list.iter().any(|s| fold.starts_with(s))
}

/// What a word on its own says about being "code".
fn code_word(fold: &str) -> Option<Kind> {
    // "r/ClaudeCode", "example.code" are names.
    if fold.contains(['/', '.', '@', '_']) {
        return None;
    }
    if SURE_INSIDE.iter().any(|s| fold.contains(s)) {
        return Some(Kind::Code(Sense::SignIn));
    }
    if let Some((at, word)) = CODE_INSIDE.iter().find_map(|s| fold.rfind(s).map(|at| (at, s))) {
        let (left, right) = (&fold[..at], &fold[at + word.len()..]);
        let beside = |list: &[&str]| list.iter().any(|s| left.ends_with(s) || right.starts_with(s));
        return Some(match () {
            _ if beside(TRADE_INSIDE) => Kind::OtherCode,
            _ if beside(SIGN_IN_INSIDE) || SIGN_IN_INSIDE.iter().any(|s| fold.contains(s)) => Kind::Code(Sense::SignIn),
            _ => Kind::Code(Sense::Bare),
        });
    }
    if is_kod(fold)
        || matches!(fold, "cod" | "codul" | "codigo" | "codigos" | "codice" | "codici")
        || CODE_STARTS.iter().any(|s| fold.starts_with(s) && fold.chars().count() <= s.chars().count() + 5)
    {
        return Some(Kind::Code(Sense::Bare));
    }
    let head = CODE_ENDS.iter().find_map(|s| fold.strip_suffix(s))?;
    Some(match () {
        _ if NOT_CODES.contains(&fold) => Kind::OtherCode,
        _ if head.is_empty() => Kind::Code(Sense::Bare),
        _ if begins(head, SIGN_IN_HEADS) => Kind::Code(Sense::SignIn),
        _ if begins(head, OTHER_HEADS) || begins(head, TRADE_STARTS) => Kind::OtherCode,
        _ => Kind::Code(Sense::Bare),
    })
}

impl Text {
    fn name_words(&mut self, deal: Deal) {
        for i in 0..self.words.len() {
            // "Contoso Inc. is", "ref. 482913": no sentence ends there, and
            // none begins with a small letter.
            let goes_on = self.words.get(i + 1).is_some_and(|w| w.line == self.words[i].line && w.text.starts_with(char::is_lowercase));
            let w = &mut self.words[i];
            let short = SHORT.contains(&w.fold.as_str()) || (OTHER_NUMBERS.contains(&w.fold.as_str()) && w.fold.chars().count() <= 4);
            if w.after == Some('.') && (goes_on || short) {
                w.ends = false;
            }
        }
        for i in 0..self.words.len() {
            self.words[i].kind = self.name(i, deal);
        }
        for i in 0..self.words.len() {
            if self.words[i].kind == Kind::Code(Sense::Bare) {
                self.words[i].kind = Kind::Code(self.sense(i));
            }
        }
    }

    fn name(&self, i: usize, deal: Deal) -> Kind {
        let word = &self.words[i];
        let fold = word.fold.as_str();
        // The words next to it in the same sentence.
        let left = i.checked_sub(1).map(|j| &self.words[j]).filter(|w| w.line == word.line && !w.ends);
        let right = |n: usize| self.words.get(i + n).filter(|w| w.line == word.line && self.words[i..i + n].iter().all(|w| !w.ends && w.after.is_none()));
        let signs = |w: Option<&Word>| w.is_some_and(|w| begins(&w.fold, SIGN_IN_STARTS));

        // The passcode of a video call comes with its number.
        let call = || self.words[i.saturating_sub(12)..i].iter().any(|w| begins(&w.fold, CALLS) || w.fold == "toll");
        let proves = |w: Option<&Word>| w.is_some_and(|w| begins(&w.fold, &["verif", "login", "sign", "one-time", "вход", "giris"]) || begins(&w.fold, CONFIRMS));
        if (SURE.contains(&fold) || matches!(code_word(fold), Some(Kind::Code(_)))) && !proves(left) && !proves(right(1)) && call() {
            return Kind::OtherCode;
        }
        if SURE.contains(&fold) || matches!(word.text.as_str(), "TAN" | "TANs" | "mTAN") {
            return Kind::Code(Sense::SignIn);
        }
        if let Some(kind) = code_word(fold) {
            if kind != Kind::Code(Sense::Bare) {
                return kind;
            }
            // "código de descuento", "code de la commande".
            let of = (1..4).take_while(|n| right(*n).is_some_and(|w| matches!(w.fold.as_str(), "de" | "di" | "da" | "do" | "du" | "del" | "della" | "la" | "of"))).count();
            let trade = |w: &Word| (of > 0 || !fold.starts_with("code")) && begins(&w.fold, TRADE_STARTS);
            // On a receipt it is the bank's, or the booking's.
            let confirms = |w: &Word| match deal {
                Deal::None => false,
                Deal::Sale => begins(&w.fold, &["confirm", "auth"]),
                Deal::Done => begins(&w.fold, CONFIRMS),
            };
            let other = left.is_some_and(|w| OTHER_CODES.contains(&w.fold.as_str()) || begins(&w.fold, &["rabat", "kampan", "promo", "rezerv", "reserv", "approv"]) || confirms(w))
                || right(of + 1).is_some_and(|w| OTHER_CODES.contains(&w.fold.as_str()) || trade(w) || confirms(w));
            return if other { Kind::OtherCode } else { kind };
        }
        // "One-time password", "birdəfəlik şifrə", "contraseña de un solo uso".
        if PASSWORDS.iter().any(|s| fold.contains(s)) {
            let once = |j: usize| {
                let w = &self.words[j];
                begins(&w.fold, ONCE) || (w.fold == "time" && j > 0 && self.words[j - 1].fold == "one")
            };
            let near = i.saturating_sub(4)..(i + 5).min(self.words.len());
            // "Doğrulama şifreniz", "clave dinámica".
            let sent = left.is_some_and(|w| begins(&w.fold, &["dogrula", "onay", "tesdiq", "giris", "sms"])) || right(1).is_some_and(|w| begins(&w.fold, &["sms", "dinamic"]) || (w.fold == "de" && signs(right(2))));
            if sent || near.into_iter().any(|j| self.words[j].line == word.line && once(j)) {
                return Kind::Code(Sense::SignIn);
            }
        }
        // "Verification number", "security token", "인증 번호", "mã xác minh".
        let number = matches!(fold, "number" | "numero" | "nummer" | "номер" | "token")
            && left.is_some_and(|w| begins(&w.fold, &["verif", "secur", "authent", "login", "провер"]) || (fold == "token" && POINTS.contains(&w.fold.as_str())));
        let spaced = fold.starts_with("번호") && left.is_some_and(|w| SIGN_IN_INSIDE.iter().any(|s| w.fold.ends_with(s)));
        if number || spaced || (fold == "ma" && right(1).is_some_and(|w| matches!(w.fold.as_str(), "xac" | "đang" | "bảo"))) {
            return Kind::Code(Sense::SignIn);
        }
        let in_or_up = self.words.get(i + 1).is_some_and(|w| matches!(w.fold.as_str(), "in" | "into" | "on" | "up"));
        match () {
            _ if signs(Some(word)) || (matches!(fold, "sign" | "signing" | "log" | "logging" | "logged") && in_or_up) => Kind::SignIn,
            _ if SIGN_IN_INSIDE.iter().any(|s| fold.contains(s)) => Kind::SignIn,
            _ if POINTS.contains(&fold) || ENTER.contains(&fold) => Kind::Points,
            _ if OTHER_NUMBERS.contains(&fold) || (fold.ends_with("nummer") && fold.len() > 6) => Kind::Other,
            _ => Kind::Plain,
        }
    }

    /// What the words next to "code" make of it: "your code", "verification
    /// code", "code to sign in".
    fn sense(&self, i: usize) -> Sense {
        let line = self.words[i].line;
        let around = &self.words[i.saturating_sub(4)..(i + 5).min(self.words.len())];
        // "The code above": it stands on its own there.
        let shown = self.words[i + 1..].first().is_some_and(|w| w.line == line && matches!(w.fold.as_str(), "above" | "below"));
        let has = |kind: Kind| around.iter().any(|w| w.line.abs_diff(line) <= 1 && w.kind == kind);
        match () {
            _ if has(Kind::SignIn) => Sense::SignIn,
            // "Kodunuz" is "your code" in one word.
            _ if shown || has(Kind::Points) || begins(&self.words[i].fold, &["kodunuz", "kodingiz", "koodisi"]) => Sense::Yours,
            _ => Sense::Bare,
        }
    }

    fn about(&self) -> About {
        let trade = self.words.iter().any(Word::is_trade);
        let one = |w: &Word| match w.kind {
            Kind::Code(sense) if sense > Sense::Bare => About::Code,
            Kind::Code(_) | Kind::SignIn if !trade => About::SigningIn,
            _ => About::Else,
        };
        self.words.iter().map(one).fold(About::Else, |a, b| if b > a { b } else { a })
    }

    fn deal(&self) -> Deal {
        match () {
            _ if self.words.iter().any(|w| begins(&w.fold, DONE_STARTS)) => Deal::Done,
            _ if self.words.iter().any(Word::is_trade) => Deal::Sale,
            _ => Deal::None,
        }
    }
}

impl Word {
    /// Names of shops ("booking.com") say nothing.
    fn is_trade(&self) -> bool {
        !self.text.contains('.') && (begins(&self.fold, TRADE_STARTS) || TRADE_INSIDE.iter().any(|s| self.fold.contains(s)))
    }
}

// ---- candidates ----------------------------------------------------------

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_year(digits: &str) -> bool {
    digits.len() == 4 && matches!(&digits[..2], "19" | "20")
}

/// "482913-dir", "482913'tür", "482913dir": a number with a grammatical ending.
fn without_ending(text: &str) -> &str {
    let digits = &text[..text.bytes().take_while(u8::is_ascii_digit).count()];
    if digits.len() >= 4 && ["dir", "dur", "tir", "tur"].contains(&fold(&text[digits.len()..]).as_str()) {
        return digits;
    }
    match text.rfind(['-', '\'', '’']) {
        Some(at) if text[..at].contains(|c: char| c.is_ascii_digit()) && !text[..at].contains(char::is_lowercase) => {
            let ending = text[at..].trim_start_matches(['-', '\'', '’']);
            let small = ending.chars().all(|c| c.is_lowercase() && !c.is_ascii_digit()) && (1..=5).contains(&ending.chars().count());
            if small { &text[..at] } else { text }
        }
        _ => text,
    }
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
    // "reader07", "SAVE20", "YAY2026X", "NIM-8312", "abcd1x", "7bec656": how
    // names, coupons, tickets and commits are made. "KQPM72" is no word with a
    // number.
    let stem = text.trim_end_matches(|c: char| c.is_ascii_digit());
    let letters = stem.trim_end_matches('-');
    let spoken = letters.len() < 4 || letters.to_ascii_uppercase().contains(['A', 'E', 'I', 'O', 'U', 'Y']);
    let hash = compact.len() >= 7 && capitals == 0 && compact.bytes().all(|b| b.is_ascii_hexdigit());
    let year = compact.as_bytes().windows(4).any(|w| w[..2] == *b"20" && matches!(w[2], b'2' | b'3') && w[3].is_ascii_digit());
    let word_and_number = digits > 0 && spoken && letters.bytes().all(|b| b.is_ascii_alphabetic());
    let named = word_and_number || year || hash || (capitals == 0 && digits == 1);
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
            // Rows of single digits longer than any code: a scale, a table.
            let row = self.row(i);
            if row > 8 {
                i += row;
                continue;
            }
            let found = self.spread(i).or_else(|| self.grouped(i)).or_else(|| self.single(i));
            i = found.as_ref().map_or(i, |c| c.to) + 1;
            out.extend(found);
        }
        out
    }

    /// How many single characters stand in a row here, a cell or a line for
    /// each: "4 8 3 9 2 0".
    fn row(&self, from: usize) -> usize {
        let one = |w: &Word| w.text.len() == 1 && (w.text.as_bytes()[0].is_ascii_digit() || w.text.as_bytes()[0].is_ascii_uppercase());
        let words = &self.words[from..];
        // All on one line, or each on its own.
        let in_line = words.get(1).is_some_and(|w| w.line == words[0].line);
        let follows = |(i, w): &(usize, &Word)| {
            let step = w.line - words[i.saturating_sub(1)].line;
            one(w) && (*i == 0 || if in_line { step == 0 } else { (1..=2).contains(&step) })
        };
        words.iter().enumerate().take_while(follows).count()
    }

    /// Characters that count up or down are a scale to rate something on.
    fn spread(&self, from: usize) -> Option<Candidate> {
        let code: String = self.words[from..from + self.row(from)].iter().map(|w| w.text.as_str()).collect();
        let digits = code.bytes().filter(u8::is_ascii_digit).count();
        let steps = |by: i16| code.as_bytes().windows(2).all(|d| i16::from(d[1]) - i16::from(d[0]) == by);
        if !(4..=8).contains(&code.len()) || digits == 0 || steps(1) || steps(-1) {
            return None;
        }
        let shape = if digits == code.len() { Shape::Digits } else { Shape::Mixed };
        Some(Candidate { from, to: from + code.len() - 1, code, shape })
    }

    /// "482 913", "1234 5678": two groups of the same size, or "code: 48 29 13".
    /// More numbers in a row are a phone or a card.
    fn grouped(&self, from: usize) -> Option<Candidate> {
        let first = &self.words[from];
        let number = |w: &&Word| w.line == first.line && all_digits(&w.text);
        if self.words[..from].last().as_ref().is_some_and(|w| number(w) && w.text.len() > 1 && w.after.is_none()) {
            return None;
        }
        let run: Vec<&Word> = self.words[from..].iter().take_while(number).take(4).collect();
        let (a, b) = (run.first()?, run.get(1)?);
        let introduced = from > 0 && self.words[from - 1].after == Some(':');
        if introduced && run.len() == 3 && run.iter().all(|w| w.text.len() == 2) {
            return Some(Candidate { from, to: from + 2, code: run.iter().map(|w| w.text.as_str()).collect(), shape: Shape::Digits });
        }
        let fits = a.text.len() == b.text.len() && (3..=4).contains(&a.text.len()) && a.after.is_none() && b.before.is_none();
        // "482 913 004#" is typed on a phone.
        let hash = b.after.is_none() && self.words.get(from + 2).is_some_and(|w| w.line == first.line && w.text.ends_with('#'));
        let more = hash || run.len() == 4 || run.get(2).is_some_and(|c| c.text.len() == b.text.len() && b.after.is_none());
        (fits && !more).then(|| Candidate { from, to: from + 1, code: format!("{}{}", a.text, b.text), shape: Shape::Digits })
    }

    fn single(&self, from: usize) -> Option<Candidate> {
        let text = without_ending(&self.words[from].text);
        // "G-482913": the letter is on the page already.
        let digits = text.strip_prefix("G-").or(text.strip_prefix("FB-")).filter(|t| all_digits(t)).unwrap_or(text);
        let halves = digits.split_once('-').filter(|(a, b)| all_digits(a) && all_digits(b) && a.len() == b.len() && (3..=4).contains(&a.len()));
        let (code, shape) = if let Some((a, b)) = halves {
            (format!("{a}{b}"), Shape::Digits)
        } else if all_digits(digits) && (4..=8).contains(&digits.len()) {
            (digits.to_string(), Shape::Digits)
        } else {
            (text.to_string(), letters_shape(text)?)
        };
        Some(Candidate { from, to: from, code, shape })
    }
}

// ---- judging -------------------------------------------------------------

/// How sure a candidate is, and the word for "code" that made it one.
struct Verdict {
    score: i32,
    /// None: only the kind of mail did.
    label: Option<usize>,
    /// Right behind that word, or stated by the sentence.
    direct: bool,
}

impl Text {
    /// The code this text gives, with how sure that is.
    fn best_code(&self, about: About) -> Option<(i32, String)> {
        let mut best: Option<(i32, String)> = None;
        // A word for "code" that has its code gives no second one further
        // down: "Your code: K7Q2MX", and a postcode at the end.
        let mut taken = None;
        for candidate in self.candidates() {
            let Some(found) = self.judge(&candidate, about) else { continue };
            if found.label.is_some() && found.label == taken && !found.direct {
                continue;
            }
            if found.direct {
                taken = found.label;
            }
            if best.as_ref().is_none_or(|(b, _)| found.score > *b) {
                best = Some((found.score, candidate.code));
            }
        }
        best
    }

    /// The words before a candidate in the same sentence and line, nearest
    /// first.
    fn clause(&self, c: &Candidate) -> impl Iterator<Item = &Word> {
        let line = self.words[c.from].line;
        self.words[..c.from].iter().rev().take_while(move |w| w.line == line && !w.ends)
    }

    /// "Your code is 482913", "Code for signing in: 482913", "Kodunuz
    /// 482913-dir".
    fn is_stated(&self, c: &Candidate) -> bool {
        let ending = without_ending(&self.words[c.to].text).len() < self.words[c.to].text.len();
        let says = self.clause(c).next().is_some_and(|w| w.after == Some(':') || (w.after.is_none() && (ending || IS.contains(&w.fold.as_str()))));
        says && self.clause(c).find(|w| matches!(w.kind, Kind::Code(_) | Kind::OtherCode)).is_some_and(|w| w.kind != Kind::OtherCode)
    }

    /// Whether this text calls `code` one, and does not only have it in it.
    fn states(&self, code: &str) -> bool {
        let label = |w: &Word| matches!(w.kind, Kind::Code(_));
        self.candidates().iter().filter(|c| c.code == code).any(|c| {
            self.is_stated(c) || c.from.checked_sub(1).is_some_and(|i| label(&self.words[i])) || self.words[c.to + 1..].iter().take(5).any(label)
        })
    }

    /// "Exit code", "Fənnin kodu", "code de retrait", "Portkod": a code of a
    /// kind nobody has listed, unless the mail is about signing in.
    fn is_vague(&self, label: usize, c: &Candidate, title: About) -> bool {
        if title == About::Code || (title == About::SigningIn && c.code.len() == 6) {
            return false;
        }
        let word = &self.words[label];
        // Only in the scripts whose words are listed well enough.
        let known_script = |w: &Word| w.text.starts_with(|c: char| c.is_alphabetic() && !matches!(c, '\u{370}'..='\u{3ff}' | '\u{530}'..));
        let unknown = |w: &Word| w.line == word.line && matches!(w.kind, Kind::Plain | Kind::Other) && known_script(w) && !ARTICLES.contains(&w.fold.as_str()) && !IS.contains(&w.fold.as_str());
        let before = label.checked_sub(1).map(|i| &self.words[i]).is_some_and(|w| !w.ends && w.after.is_none() && unknown(w));
        let between = label < c.from && word.after.is_none() && self.words[label + 1..c.from].iter().any(unknown);
        let joined = known_script(word) && CODE_ENDS.iter().any(|s| word.fold.strip_suffix(s).is_some_and(|head| !head.is_empty()));
        before || between || joined
    }

    /// Whether the text says that this is something else.
    fn is_other(&self, c: &Candidate, stated: bool) -> bool {
        let (first, last) = (&self.words[c.from], &self.words[c.to]);
        // "The phone ending in 4417", "4417 ilə bitən nömrə".
        let ending = self.clause(c).take(2).any(|w| begins(&w.fold, ENDINGS)) || self.words[c.to + 1..].iter().take(2).any(|w| w.line == last.line && w.fold == "biten");
        // "+1 650 555 0134".
        let phone = self.clause(c).find(|w| !all_digits(&w.text)).is_some_and(|w| w.text.starts_with('+'));
        if ending || phone {
            return true;
        }
        let Some(previous) = c.from.checked_sub(1).map(|i| &self.words[i]) else { return false };
        // "Order 482913", also with the label on its own line above.
        let label = previous.line == first.line || self.words[..c.from].iter().rev().take(5).filter(|v| v.line == previous.line).count() < 5;
        if label && matches!(previous.kind, Kind::Other | Kind::OtherCode) && !previous.ends {
            return true;
        }
        // "We sent it to 48291034", "your code for 5512 is 482913".
        let sent = previous.fold == "to" && self.clause(c).skip(1).take(6).any(|w| begins(&w.fold, &["sent", "send", "text", "deliver"]));
        let is = self.words.get(c.to + 1).is_some_and(|w| w.line == last.line && last.after.is_none() && IS.contains(&w.fold.as_str()));
        let another = || self.words.get(c.to + 2).is_some_and(|w| w.line == last.line && w.text.len() >= 3 && w.text.starts_with(|c: char| c.is_ascii_digit()));
        sent || previous.fold == "not" || (is && !stated && another())
    }

    fn judge(&self, c: &Candidate, title: About) -> Option<Verdict> {
        let about = title > About::Else;
        let (first, last) = (&self.words[c.from], &self.words[c.to]);
        let previous = c.from.checked_sub(1).map(|i| &self.words[i]);
        let next = self.words.get(c.to + 1);
        let starts_line = previous.is_none_or(|w| w.line < first.line);
        let ends_line = next.is_none_or(|w| w.line > last.line);
        let alone = starts_line && ends_line;
        let stated = self.is_stated(c);
        // "482913 items".
        let counts = next.is_some_and(|w| w.line == last.line && last.after.is_none() && UNITS.contains(&w.fold.as_str()));
        if counts || self.is_other(c, stated) {
            return None;
        }

        // Letters and digits near talk of buying are a coupon, and there
        // "code" alone is any code.
        let near = &self.words[c.from.saturating_sub(40)..(c.to + 40).min(self.words.len())];
        let trade = near.iter().any(Word::is_trade);
        let sale = |w: &Word| w.text.ends_with('%') || SALE_WORDS.contains(&w.fold.as_str());
        let coupon = c.shape != Shape::Digits && (trade || (c.shape == Shape::Doubtful && near.iter().any(sale)));
        let weight = |sense: Sense| match sense {
            Sense::SignIn => 6,
            _ if coupon => -20,
            Sense::Yours => 5,
            Sense::Bare if trade => -20,
            Sense::Bare => 0,
        };

        // "Customer: 482913" is called something else by its own line.
        let colon = previous.is_some_and(|w| w.after == Some(':'));
        let elsewhere = colon
            && !starts_line
            && !stated
            && previous.is_some_and(|w| !matches!(w.kind, Kind::Points | Kind::SignIn) && !UNITS.contains(&w.fold.as_str()));
        let introduced = stated || (colon && !elsewhere);

        // The nearest word for "code" before it, and after it.
        let mut score = None;
        let mut called = None;
        let mut ends = 0;
        for (d, w) in self.words[..c.from].iter().rev().enumerate().take(60) {
            ends += usize::from(w.ends);
            let blank = first.line - w.line;
            if elsewhere || w.kind == Kind::OtherCode {
                break;
            }
            if let Kind::Code(sense) = w.kind {
                let reach = match (alone, introduced) {
                    (true, _) => 60,
                    (false, true) => 25,
                    (false, false) if ends == 0 && blank <= 1 => 10,
                    (false, false) if starts_line || previous.is_some_and(|p| p.ends) => 14,
                    _ => 0,
                };
                // "The code loads 331840 rows": a number on the way.
                let named = sense > Sense::Bare || introduced || d == 0 || ends_line || last.after.is_some();
                if d < reach && named && (sense > Sense::Bare || !self.is_vague(c.from - 1 - d, c, title)) {
                    score = Some(10 - (d as i32 / 6) + weight(sense));
                    called = Some((c.from - 1 - d, sense, d == 0 || stated));
                }
                break;
            }
        }
        for (d, w) in self.words[c.to + 1..].iter().enumerate().take(12) {
            if let Kind::Code(sense) = w.kind {
                let named = sense > Sense::Bare || alone || d <= 1 || next.is_some_and(|w| IS.contains(&w.fold.as_str()));
                let near = w.line == last.line || (alone && w.line - last.line <= 3);
                if near && named && !last.ends && (sense > Sense::Bare || !self.is_vague(c.to + 1 + d, c, title)) {
                    let after = 10 - d as i32 / 2 + weight(sense);
                    if score.is_none_or(|s| after > s) {
                        (score, called) = (Some(after), Some((c.to + 1 + d, sense, d < 4)));
                    }
                }
                break;
            }
            if w.ends || w.kind == Kind::OtherCode {
                break;
            }
        }
        // No word for "code" at all: "use 482913 to sign in", or a number set
        // apart in a mail about signing in. Six digits, as a postcode or a
        // customer's number seldom has.
        let mut score = score.filter(|s| *s >= 0).or_else(|| {
            let after = || self.words[c.to + 1..].iter().take_while(|w| w.line == last.line);
            let signs = |w: &Word| w.kind == Kind::SignIn;
            // "Verwenden Sie 482913".
            let verb = self.clause(c).find(|w| w.fold != "sie").filter(|w| w.kind == Kind::Points);
            let to_sign_in = verb.is_some_and(|w| after().take(8).any(signs) || (ENTER.contains(&w.fold.as_str()) && self.clause(c).take(10).any(signs)));
            let to_go_on = previous.is_some_and(|w| w.fold == "enter") && after().nth(1).is_some_and(|w| ["continue", "proceed", "finish", "complete"].contains(&w.fold.as_str()));
            let boxed = c.from < c.to && matches!((first.before, last.after), (Some('['), Some(']')) | (Some('('), Some(')')));
            let set_apart = alone || boxed || previous.is_some_and(|w| w.kind == Kind::SignIn && w.after == Some(':') && w.fold != "login");
            match c.code.len() {
                // The subject has called it a code already.
                _ if title == About::Code && alone && c.shape != Shape::Doubtful => Some(8),
                _ if c.shape != Shape::Digits => None,
                5.. if to_sign_in => Some(9),
                6 if to_go_on || (about && boxed) => Some(9),
                6 if about && set_apart => Some(6),
                _ => None,
            }
        })?;
        score += if alone { 6 } else { 0 } + if about { 3 } else { 0 } + if introduced { 3 } else { 0 };
        // Letters that may be a word: "Your code: BANKET", or on the line
        // below "Login code". A name with a number needs the plainest words.
        let sign_in = matches!(called, Some((_, Sense::SignIn, _)));
        let below = alone && previous.is_some_and(|w| w.kind == Kind::Code(Sense::SignIn));
        let further = alone && called.is_some_and(|(at, ..)| at < c.from && c.from - at <= 14);
        let only_letters = !c.code.contains(|c: char| c.is_ascii_digit());
        score += match (c.shape, c.code.len()) {
            (Shape::Digits, 6) => 3,
            (Shape::Digits, _) => 1,
            (Shape::Mixed, _) => 0,
            (Shape::Doubtful, _) if only_letters && ends_line && (introduced || below) => 0,
            (Shape::Doubtful, _) if !only_letters && sign_in && (stated || below || further) => 0,
            (Shape::Doubtful, _) => return None,
        };
        // "2048" is a year, unless the text says what else it is.
        let yours = called.is_some_and(|(at, sense, _)| sense > Sense::Bare && (stated || (alone && at + 1 == c.from)));
        if is_year(&c.code) && !yours {
            return None;
        }
        // Letters and digits are a name, a model or a coupon unless the text
        // is sure.
        let needed = if c.shape == Shape::Digits { 12 } else { 17 };
        let (label, direct) = called.map_or((None, false), |(at, _, direct)| (Some(at), direct));
        (score >= needed).then_some(Verdict { score, label, direct })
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
            let found = code(subject, &body.replace(" / / ", "\n\n").replace(" / ", "\n"));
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
    fn grammatical_endings_are_not_part_of_the_code() {
        check(
            "Giriş | Kodunuz 831204-dir. | 831204
            Giriş | Doğrulama kodunuz 831204'tür. | 831204
            Giriş | Doğrulama kodunuz 831204’tür. | 831204
            Giriş | Kodunuz 831204dir. | 831204
            Giriş | Kodunuz K7Q2MX-dir. | K7Q2MX
            Account verification | Verify your e-mail / >>>831204<<< / Go on with the code above to get full access to rewards and offers. | 831204
            Giriş | Kod 831-204-dür | 831204",
        );
    }

    #[test]
    fn codes_are_read_in_unusual_layouts() {
        check(
            "Bestätige deine E-Mail | Dein Code lautet: 83 12 04 | 831204
            您的验证码 | 您的验证码是831204,5分钟内有效。 | 831204
            Il tuo codice di accesso | Inserisci 831204 per accedere al tuo account. | 831204
            Invitation to a meeting | Meeting ID: 884 2210 7755 / Passcode: 554120 | none
            Your account | Member since: 12 03 24 | none",
        );
    }

    #[test]
    fn a_code_of_a_kind_nobody_listed_is_left_alone() {
        check(
            "Monthly bill | Subscriber code: 9930184 / Amount due: 31.20 | none
            Hesab | Müqavilə kodu: 9930184 / Borc: 7.15 AZN | none
            Colis | Code de retrait : 448120 | none
            Synk | Portkod: 5512 | none
            Your stay | The lockbox code is 3318. Check-in after 15:00. | none
            Biletiniz hazırdır | Bilet kodu: 88401277 | none
            Hello | Your Example code: 5512 | 5512
            Your Example code | Example code: 5512 | 5512
            Anmeldung | Gib diesen Code ein: 82570 | 82570",
        );
    }

    #[test]
    fn numbers_near_talk_of_code_are_left_alone() {
        check(
            "Slow import | I profiled the code and it reads 331840 entries at start. | none
            Our report | We cleaned the code, closed 4822 tickets and served 331840 requests. | none
            How we moved 120000 pages of code to Rust | A long read. | none
            Phone added | The phone number ending in 4417 will now receive verification codes. | none
            Nömrə | 4417 ilə bitən nömrəyə təsdiq kodu göndəriləcək. | none
            New account | Login: 831746 / Password: the one you chose | none",
        );
    }

    #[test]
    fn what_confirms_a_payment_or_a_booking_is_no_code_to_type() {
        check(
            "Ödəniş qəbzi | Məbləğ: 25.00 AZN / Təsdiq kodu: 730518 / RRN: 512345678901 | none
            Payment received | Amount: 25.00 / Authorization code: 730518 | none
            Your flight to Baku | Confirmation code: K7Q2MX / Terminal 1 | none
            Ödənişin təsdiqi | Məbləğ: 25.00 AZN / Təsdiq kodu: 730518 / Kodu heç kimə deməyin | 730518
            OTP for your card payment | 4926 is the OTP for your payment of AZN 45.00 | 4926",
        );
    }

    #[test]
    fn passcodes_of_calls_are_left_alone() {
        check(
            "Приглашение | Идентификатор конференции: 884 2210 7755 / Код доступа: 554120 | none
            Toplantı daveti | Toplantı Kimliği: 884 2210 7755 / Geçiş Kodu: 554120 | none
            Invitación | ID de reunión: 884 2210 7755 / Código de acceso: 554120 | none
            Weekly sync | Meeting number (access code): 2345 678 9012 / Access code: 234 567 8901 | none
            Weekly sync | Join by phone / +1 650 555 0134 PIN: 482 913 004# | none
            Sign in to Example Meetings | Example Meetings / Your verification code: 554120 | 554120",
        );
    }

    #[test]
    fn a_subject_that_promises_a_code_is_enough_to_know_it() {
        check(
            "Your verification code | Hi Sam, / 4417 / It is valid for 10 minutes. | 4417
            Your login code | Hi Sam, / K7R2MX / Valid for 15 minutes. | K7R2MX
            Your login code for server 5512 | Hi Sam, / 640195 / It expires in 10 minutes. | 640195
            Your order | Hi Sam, / 4417 / See you soon. | none",
        );
    }

    #[test]
    fn a_dot_after_a_short_word_ends_no_sentence() {
        check(
            "Hello | Your verification code for Example Ltd. is 640195. It expires soon. | 640195
            Hello | Hi Dr. Sam, your code for Example Inc. is 640195 | 640195
            Hello | Your code has been sent. Order 640195 is on its way. | none",
        );
    }

    #[test]
    fn a_year_is_a_code_only_when_it_is_called_one() {
        check(
            "Example | Your Example code is 1987. Never share it. | 1987
            Your code | Your verification code: / 2048 / Valid for 5 minutes | 2048
            Your verification code | See the picture. / 2026 / Example Inc. | none
            New dress code | From 2027 on. | none",
        );
    }

    #[test]
    fn a_letter_code_may_stand_below_its_sentence() {
        check(
            "Access from new computer | Here is the login code you need for the account someplayer: / / TKY42 / / This mail was sent because of a login attempt. | TKY42
            Verify your email | Enter this verification code in the app: / / ABC123 / / It works once. | ABC123
            Verify your email | Enter the verification code from the app. / / ACCOUNT / / See you soon. | none",
        );
    }

    #[test]
    fn a_number_named_on_the_way_is_not_the_code() {
        check(
            "- | Your verification code for order no. 55120934 is 831204 | 831204
            - | Your code for ref. 5512 is 831204 | 831204
            - | Your code for 5512 is 831204 | 831204
            - | Your code was sent to tel. 5551204. The code is 831204. | 831204
            - | We sent a code to 48291034. | none
            - | Your OTP for card no. 4821 is 831204 | 831204
            - | Your OTP for the purchase of Rs. 4599 at Example is 831204 | 831204
            - | Your OTP for online purchase of USD 129.99 on card XX4821 is 831204 | 831204
            - | Your old code 771209 is void. Your new code is 831204. | 831204
            - | Your code is 831204 / > Your code is: 771209 | 831204
            Your login code for server 5512 | Login code: 831204 | 831204
            - | Your verification code: K7Q2MX / Example Inc / 548 Market St / 94104 | K7Q2MX
            Re: your code | Thanks! Ring me: 8312 0457 | none
            Never share your codes | Example Ltd, Company no. 831204 | none",
        );
    }

    #[test]
    fn other_kinds_of_code_are_left_alone() {
        check(
            "Korting | Je kortingscode: WINTER20 | none
            Bestellung | Ihr Gutscheincode: 551209 | none
            Zamówienie | Kod produktu: 551209 | none
            Замовлення | Код товару: 551209 | none
            ご注文 | 商品コード：551209 | none
            주문 | 상품코드: 551209 | none
            สินค้า | รหัสสินค้า: 551209 | none
            Oferta | Tu código de descuento: 551209 | none
            Offre | Code de la commande: 551209 | none
            Your receipt from Example | Total paid 12.00 / Authorization code: 083120 | none
            Reservation confirmed | Confirmation code / HMAB12CD34 | none
            Faturanız hazır | Abone kodu: 83120457 | none
            Welcome! | Your welcome code / Your code: NIMBUS10 | none
            Hallo | 20% Rabatt / Dein Code: SOMMER25 | none
            Yeni il | Kodunuz: YAY2026X | none
            New in: tan boots | Tan 1204 leather boots | none
            [example/app] Refactor sign-in code (7bec656) | - | none
            NIM-8312 login code expires too early | - | none
            How did we do? | Rate our sign-in code / 5 4 3 2 1 | none
            Your code | 0 5 0 8 3 1 2 0 4 5 | none",
        );
    }

    #[test]
    fn mail_about_signing_in_has_other_numbers_too() {
        check(
            "Verify your email | Example Inc / 548 Market St / 94104 / USA | none
            Your trading account | Login: 83120457 | none
            Security alert | Request: 83120457 | none
            Sign-in help | Enter 831204 to continue | 831204",
        );
    }

    #[test]
    fn one_time_passwords_in_many_languages() {
        check(
            "- | Ihr Einmalpasswort lautet 831204 | 831204
            - | Votre mot de passe à usage unique est 831204 | 831204
            - | Tu contraseña de un solo uso es 831204 | 831204
            - | Sua senha de uso único é 831204 | 831204
            - | La tua password monouso è 831204 | 831204
            - | Twoje hasło jednorazowe: 831204 | 831204
            - | Je eenmalige wachtwoord is 831204 | 831204
            - | Ваш одноразовий пароль: 831204 | 831204
            - | Birdəfəlik parolunuz 831204 | 831204
            - | كلمة المرور لمرة واحدة هي 831204 | 831204
            - | ワンタイムパスワードは831204です | 831204
            - | 일회용 비밀번호는 831204 입니다 | 831204
            - | 您的一次性密码是831204 | 831204
            - | Mã xác minh của bạn là 831204 | 831204
            - | 你的安全代码为：831204 | 831204
            - | 您的验证码为：831204，5分钟内有效 | 831204
            - | 【云端】831204（登录验证码），请勿泄露 | 831204
            - | 인증 번호: 831204 | 831204
            - | Az ellenőrző kódod: 831204 | 831204
            - | Your security token is 831204 | 831204
            - | Your verification number is 831204 | 831204
            - | Your code is 831204,valid for 5 minutes | 831204",
        );
    }

    #[test]
    fn letters_are_read_in_a_plain_sentence() {
        check(
            "- | Your login code is KQPM72. | KQPM72
            - | Your verification code is aB3xK9. | aB3xK9
            - | Your verification code is k7q2mx. | k7q2mx
            Your code | Your code is: / K 7 Q 2 M X / Thanks | K7Q2MX",
        );
    }

    #[test]
    fn a_subject_is_enough_only_when_it_states_the_code() {
        for (subject, code) in [
            ("482913 is your Example code", Some("482913")),
            ("Your Example verification code is 482913", Some("482913")),
            ("Kodunuz: 482 913", Some("482913")),
            ("Your code 551902 15 min", Some("551902")),
            ("Your sign-in code (482913)", Some("482913")),
            ("Your login code for server 5512", None),
            ("Your order 551902 has shipped", None),
        ] {
            assert_eq!(super::stated_code(subject).as_deref(), code, "{subject}");
        }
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
