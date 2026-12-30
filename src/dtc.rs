//! Trouble code decoding, with a short plain-language meaning for the codes a
//! person actually sees, and a structural explanation for everything else.
//!
//! The wording here is deliberately short. It is what the terminal prints next
//! to the code, not a repair manual.

/// One decoded trouble code.
#[derive(Debug, Clone, PartialEq)]
pub struct TroubleCode {
    pub code: String,
    pub system: System,
    pub severity: Severity,
    pub meaning_en: String,
    pub meaning_ar: String,
    /// True when the meaning came from the built-in table, false when it was
    /// derived from the code's structure.
    pub known: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Powertrain,
    Chassis,
    Body,
    Network,
}

impl System {
    pub fn label(self) -> &'static str {
        match self {
            System::Powertrain => "powertrain",
            System::Chassis => "chassis",
            System::Body => "body",
            System::Network => "network",
        }
    }

    pub fn label_ar(self) -> &'static str {
        match self {
            System::Powertrain => "مجموعة نقل الحركة",
            System::Chassis => "الشاسيه",
            System::Body => "جسم السيارة",
            System::Network => "شبكة الاتصال",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Monitor,
    FixSoon,
    Stop,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Monitor => "monitor",
            Severity::FixSoon => "fix soon",
            Severity::Stop => "stop driving",
        }
    }

    pub fn label_ar(self) -> &'static str {
        match self {
            Severity::Info => "معلومة",
            Severity::Monitor => "تحت المراقبة",
            Severity::FixSoon => "يجب الإصلاح قريبًا",
            Severity::Stop => "أوقف القيادة",
        }
    }
}

/// Two bytes from a mode 03/07/0A reply to a code string such as `P0301`.
pub fn decode(first: u8, second: u8) -> Option<String> {
    if first == 0 && second == 0 {
        return None;
    }
    let letter = match first >> 6 {
        0 => 'P',
        1 => 'C',
        2 => 'B',
        _ => 'U',
    };
    let first_digit = (first >> 4) & 0x03;
    let second_digit = first & 0x0F;
    Some(format!("{letter}{first_digit}{second_digit:X}{second:02X}"))
}

/// Decode a flat list of bytes into codes, ignoring the padding zeros that
/// adapters leave at the end of a reply.
pub fn decode_all(bytes: &[u8]) -> Vec<String> {
    bytes
        .chunks(2)
        .filter(|pair| pair.len() == 2)
        .filter_map(|pair| decode(pair[0], pair[1]))
        .collect()
}

pub fn describe(code: &str) -> TroubleCode {
    let code = code.trim().to_ascii_uppercase();
    let system = match code.chars().next() {
        Some('P') => System::Powertrain,
        Some('C') => System::Chassis,
        Some('B') => System::Body,
        _ => System::Network,
    };
    if let Some(entry) = lookup(&code) {
        return TroubleCode {
            code,
            system,
            severity: entry.severity,
            meaning_en: entry.en.to_string(),
            meaning_ar: entry.ar.to_string(),
            known: true,
        };
    }
    let (meaning_en, meaning_ar, severity) = structural(&code, system);
    TroubleCode { code, system, severity, meaning_en, meaning_ar, known: false }
}

struct Entry {
    code: &'static str,
    severity: Severity,
    en: &'static str,
    ar: &'static str,
}

const TABLE: &[Entry] = &[
    Entry { code: "P0100", severity: Severity::FixSoon, en: "Mass air flow circuit malfunction", ar: "عطل في دائرة حساس تدفق الهواء" },
    Entry { code: "P0101", severity: Severity::FixSoon, en: "Mass air flow range or performance problem", ar: "قراءة حساس تدفق الهواء خارج المدى المتوقع" },
    Entry { code: "P0113", severity: Severity::Monitor, en: "Intake air temperature sensor circuit high", ar: "إشارة حساس حرارة هواء السحب عالية" },
    Entry { code: "P0117", severity: Severity::FixSoon, en: "Engine coolant temperature circuit low", ar: "إشارة حساس حرارة سائل التبريد منخفضة" },
    Entry { code: "P0128", severity: Severity::Monitor, en: "Coolant temperature below thermostat regulating temperature", ar: "حرارة المحرك لا تصل إلى حرارة عمل الثرموستات" },
    Entry { code: "P0171", severity: Severity::FixSoon, en: "Fuel system too lean, bank 1", ar: "خليط الوقود فقير جدًا في البنك الأول" },
    Entry { code: "P0172", severity: Severity::FixSoon, en: "Fuel system too rich, bank 1", ar: "خليط الوقود غني جدًا في البنك الأول" },
    Entry { code: "P0174", severity: Severity::FixSoon, en: "Fuel system too lean, bank 2", ar: "خليط الوقود فقير جدًا في البنك الثاني" },
    Entry { code: "P0300", severity: Severity::Stop, en: "Random or multiple cylinder misfire detected", ar: "احتراق غير منتظم في أكثر من أسطوانة" },
    Entry { code: "P0301", severity: Severity::Stop, en: "Cylinder 1 misfire detected", ar: "احتراق غير منتظم في الأسطوانة 1" },
    Entry { code: "P0302", severity: Severity::Stop, en: "Cylinder 2 misfire detected", ar: "احتراق غير منتظم في الأسطوانة 2" },
    Entry { code: "P0303", severity: Severity::Stop, en: "Cylinder 3 misfire detected", ar: "احتراق غير منتظم في الأسطوانة 3" },
    Entry { code: "P0304", severity: Severity::Stop, en: "Cylinder 4 misfire detected", ar: "احتراق غير منتظم في الأسطوانة 4" },
    Entry { code: "P0325", severity: Severity::Monitor, en: "Knock sensor circuit malfunction, bank 1", ar: "عطل في دائرة حساس الطرق" },
    Entry { code: "P0335", severity: Severity::Stop, en: "Crankshaft position sensor A circuit malfunction", ar: "عطل في دائرة حساس موضع عمود الكرنك" },
    Entry { code: "P0340", severity: Severity::FixSoon, en: "Camshaft position sensor A circuit malfunction", ar: "عطل في دائرة حساس موضع عمود الكامات" },
    Entry { code: "P0401", severity: Severity::Monitor, en: "Exhaust gas recirculation flow insufficient", ar: "تدفق غاز العادم المرتجع غير كافٍ" },
    Entry { code: "P0420", severity: Severity::Monitor, en: "Catalyst efficiency below threshold, bank 1", ar: "كفاءة المحول الحفاز أقل من الحد المطلوب" },
    Entry { code: "P0442", severity: Severity::Monitor, en: "Evaporative emission system small leak detected", ar: "تسريب صغير في منظومة أبخرة الوقود" },
    Entry { code: "P0455", severity: Severity::Monitor, en: "Evaporative emission system large leak detected", ar: "تسريب كبير في منظومة أبخرة الوقود" },
    Entry { code: "P0500", severity: Severity::FixSoon, en: "Vehicle speed sensor malfunction", ar: "عطل في حساس سرعة السيارة" },
    Entry { code: "P0505", severity: Severity::Monitor, en: "Idle control system malfunction", ar: "عطل في منظومة التحكم في سرعة التباطؤ" },
    Entry { code: "P0562", severity: Severity::Monitor, en: "System voltage low", ar: "جهد كهرباء السيارة منخفض" },
    Entry { code: "P0600", severity: Severity::FixSoon, en: "Serial communication link malfunction", ar: "عطل في خط الاتصال التسلسلي بين الوحدات" },
    Entry { code: "P0700", severity: Severity::FixSoon, en: "Transmission control system malfunction, code stored in the gearbox module", ar: "عطل في منظومة التحكم في ناقل الحركة، الكود مسجل في وحدة الفتيس" },
    Entry { code: "P0740", severity: Severity::FixSoon, en: "Torque converter clutch circuit malfunction", ar: "عطل في دائرة قابض محول العزم" },
    Entry { code: "C0035", severity: Severity::FixSoon, en: "Left front wheel speed sensor circuit malfunction", ar: "عطل في حساس سرعة العجلة الأمامية اليسرى" },
    Entry { code: "U0100", severity: Severity::FixSoon, en: "Lost communication with the engine control module", ar: "انقطاع الاتصال مع وحدة التحكم في المحرك" },
    Entry { code: "U0121", severity: Severity::FixSoon, en: "Lost communication with the ABS control module", ar: "انقطاع الاتصال مع وحدة التحكم في الفرامل المانعة للانغلاق" },
];

fn lookup(code: &str) -> Option<&'static Entry> {
    TABLE.iter().find(|entry| entry.code == code)
}

fn structural(code: &str, system: System) -> (String, String, Severity) {
    let second = code.chars().nth(1).and_then(|c| c.to_digit(10)).unwrap_or(0);
    let severity = match second {
        0 => Severity::Monitor,
        _ => Severity::FixSoon,
    };
    let (en_group, ar_group) = match (system, second) {
        (System::Powertrain, 0) => ("fuel and air metering, or an auxiliary emission control", "منظومة الوقود والهواء أو أحد ملحقات التحكم في العادم"),
        (System::Powertrain, 1) => ("fuel and air metering", "منظومة الوقود والهواء"),
        (System::Powertrain, 2) => ("fuel and air metering, injector circuit", "منظومة الوقود والهواء ودائرة البخاخات"),
        (System::Powertrain, 3) => ("ignition system or misfire", "منظومة الإشعال أو احتراق غير منتظم"),
        (System::Powertrain, 4) => ("auxiliary emission controls", "ملحقات التحكم في العادم"),
        (System::Powertrain, 5) => ("vehicle speed, idle control and auxiliary inputs", "سرعة السيارة والتحكم في التباطؤ والمداخل المساعدة"),
        (System::Powertrain, 6) => ("computer output circuit", "دائرة خرج وحدة التحكم"),
        (System::Powertrain, 7) | (System::Powertrain, 8) => ("transmission", "ناقل الحركة"),
        (System::Chassis, _) => ("brakes, steering or suspension", "الفرامل أو التوجيه أو التعليق"),
        (System::Body, _) => ("body electronics, airbags or climate", "إلكترونيات الجسم أو الوسائد الهوائية أو التكييف"),
        (System::Network, _) => ("communication between control modules", "الاتصال بين وحدات التحكم"),
        _ => ("powertrain", "مجموعة نقل الحركة"),
    };
    (
        format!("Manufacturer-specific or unlisted code in {en_group}"),
        format!("كود خاص بالشركة المصنعة أو غير مدرج في {ar_group}"),
        severity,
    )
}
