//! 多语言本地化 (与原版 Twinkle Tray 相同的 37 种语言, 自动跟随 Windows UI 语言)。

use windows::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Debug, Clone, Copy)]
pub struct Strings {
    pub code: &'static str,
    pub title: &'static str,
    pub detecting: &'static str,
    pub no_displays: &'static str,
    pub refresh: &'static str,
    pub turn_off: &'static str,
    pub autostart: &'static str,
    pub quit: &'static str,
    pub display: &'static str,
}

/// 根据 Windows UI 语言 ID (`GetUserDefaultUILanguage`) 返回对应语言包, 未匹配时回退到英文。
pub fn current() -> &'static Strings {
    from_lang_id(unsafe { GetUserDefaultUILanguage() })
}

pub fn from_lang_id(lang_id: u16) -> &'static Strings {
    let primary = lang_id & 0x03FF;
    let sub = lang_id >> 10;
    let code = match primary {
        0x01 => "ar",
        0x2C => "az",
        0x45 => "bn",
        0x92 => "ckb",
        0x05 => "cs",
        0x07 => "de",
        0x08 => "el",
        0x09 => "en",
        0x0A => "es",
        0x29 => "fa",
        0x0B => "fi",
        0x0C => "fr",
        0x0D => "he",
        0x39 => "hi",
        0x1A => "hr",
        0x0E => "hu",
        0x21 => "id",
        0x10 => "it",
        0x11 => "ja",
        0x12 => "ko",
        0x27 => "lt",
        0x14 => "nb",
        0x13 => "nl",
        0x15 => "pl",
        0x16 => if sub == 0x01 { "pt-BR" } else { "pt" },
        0x18 => "ro",
        0x19 => "ru",
        0x1B => "sk",
        0x1D => "sv",
        0x49 => "ta",
        0x1E => "th",
        0x1F => "tr",
        0x22 => "uk",
        0x2A => "vi",
        0x04 => match sub {
            0x02 | 0x04 => "zh_Hans",
            _ => "zh-Hant",
        },
        _ => "en",
    };
    by_code(code)
}

pub fn by_code(code: &str) -> &'static Strings {
    ALL.iter().find(|s| s.code == code).unwrap_or(&EN)
}

static EN: Strings = Strings {
    code: "en",
    title: "Adjust Brightness",
    detecting: "Detecting displays…",
    no_displays: "No compatible displays detected.",
    refresh: "Refresh displays",
    turn_off: "Turn off displays",
    autostart: "Launch at startup",
    quit: "Quit",
    display: "Display",
};

pub static ALL: &[Strings] = &[
    Strings { code: "ar", title: "تعديل السطوع", detecting: "Detecting displays…", no_displays: "لم يت العثور على شاشات متطابقة.", refresh: "تحديث الشاشة", turn_off: "ايقاف شاشة العرض", autostart: "تشغيل البرنامج عند بدء الجهاز", quit: "خروج", display: "الشاشة" },
    Strings { code: "az", title: "Parlaqlıq Sazlaması", detecting: "Detecting displays…", no_displays: "Uyğun ekran tapılmadı.", refresh: "Ekranları yenilə", turn_off: "Ekranları bağla", autostart: "Başlanğıcda işə sal", quit: "Çıxış", display: "Ekran" },
    Strings { code: "bn", title: "উজ্জ্বলতা নিয়ন্ত্রণ", detecting: "Detecting displays…", no_displays: "কোনো সামঞ্জস্যপূর্ণ ডিসপ্লে সনাক্ত করা যায়নি.", refresh: "ডিসপ্লে রিফ্রেশ করুন", turn_off: "ডিসপ্লেগুলো বন্ধ করুন", autostart: "স্টার্টআপে লঞ্চ করুন", quit: "প্রস্থান করুন", display: "ডিসপ্লে" },
    Strings { code: "ckb", title: "ڕێکخستنەکانی ڕووناکی", detecting: "Detecting displays…", no_displays: "هیچ شاشەیەکی گونجاو نەدۆزرایەوە.", refresh: "پیشاندانەکان نوێ بکەرەوە", turn_off: "شاشەکان بکوژێنەوە", autostart: "لەگەڵ داگیرساندا کارا ببە", quit: "چوونەدەرەوە", display: "پیشاندان" },
    Strings { code: "cs", title: "Úprava jasu", detecting: "Detecting displays…", no_displays: "Nebyly detekovány žádné kompatibilní monitory.", refresh: "Aktualizovat monitory", turn_off: "Vypnout všechny monitory", autostart: "Zapnout Twinkle Tray při zapnutí PC/přihlášení", quit: "Ukončit", display: "Monitor" },
    Strings { code: "de", title: "Helligkeit anpassen", detecting: "#Herausfinden Displays…", no_displays: "Keine kompatiblen Monitore gefunden.", refresh: "Monitore aktualisieren", turn_off: "Monitore ausschalten", autostart: "Mit Windows starten", quit: "Beenden", display: "Monitor" },
    Strings { code: "el", title: "Ρύθμιση φωτεινότητας", detecting: "Detecting displays…", no_displays: "Δεν εντοπίστηκαν συμβατές οθόνες.", refresh: "Ανανέωση οθονών", turn_off: "Απενεργοποιήστε τις οθόνες", autostart: "Αυτόματη εκκίνηση με τα Windows", quit: "Έξοδος", display: "Οθόνη" },
    Strings { code: "en", title: "Adjust Brightness", detecting: "Detecting displays…", no_displays: "No compatible displays detected.", refresh: "Refresh displays", turn_off: "Turn off displays", autostart: "Launch at startup", quit: "Quit", display: "Display" },
    Strings { code: "es", title: "Ajustar brillo", detecting: "Detectando exposiciones…", no_displays: "No se han detectado pantallas compatibles.", refresh: "Actualizar pantallas", turn_off: "Apagar pantallas", autostart: "Iniciar con Windows", quit: "Salir", display: "Pantalla" },
    Strings { code: "fa", title: "تنظیم روشنایی", detecting: "Detecting displays…", no_displays: "نمایشگر سازگار با برنامه یافت نشد.", refresh: "بازفراخوانی نمایشگر‌ها", turn_off: "خاموش‌کردن نمایشگرها", autostart: "راه اندازی در زمان روشن شدن", quit: "خروج", display: "نمایشگر" },
    Strings { code: "fi", title: "Säädä kirkkautta", detecting: "Havaitaan näyttöjä…", no_displays: "Yhteensopivia näyttöjä ei havaittu.", refresh: "Virkistä näytöt", turn_off: "Sammuta näytöt", autostart: "Käynnistä tietokoneen käynnistyksen yhteydessä", quit: "Poistu", display: "Näyttö" },
    Strings { code: "fr", title: "Ajuster la luminosité", detecting: "Detecting displays…", no_displays: "Aucun écran compatible détecté.", refresh: "Rafraichir la liste des écrans", turn_off: "Éteindre les écrans", autostart: "Lancement au démarrage", quit: "Quitter", display: "Écran" },
    Strings { code: "he", title: "שינוי בהירות", detecting: "Detecting displays…", no_displays: "לא זוהה מסך נתמך.", refresh: "רענן מסכים", turn_off: "כיבוי מסכים", autostart: "מופעל כשהמחשב עולה", quit: "יציעה", display: "מסך" },
    Strings { code: "hi", title: "चमक समायोजित करें", detecting: "Detecting displays…", no_displays: "कोई संगत डिस्प्ले नहीं मिला।", refresh: "रिफ्रेश डिस्प्ले", turn_off: "डिस्प्ले बंद करें", autostart: "स्टार्टअप पर लॉन्च करें", quit: "छोड़ना", display: "प्रदर्शन" },
    Strings { code: "hr", title: "Podesi svjetlinu", detecting: "Detecting displays…", no_displays: "Nije otkriven nijedan kompatibilan ekran.", refresh: "Aktualiziraj ekrane", turn_off: "Isključi ekrane", autostart: "Pokreni pri pokretanju", quit: "Zatvori program", display: "Ekran" },
    Strings { code: "hu", title: "Fényerő beállítása", detecting: "Detecting displays…", no_displays: "Nem észleltünk kompatibilis kijelzőt.", refresh: "Kijelzők frissítése", turn_off: "Kijelzők kikapcsolása", autostart: "Futtatás rendszerindításkor", quit: "Kilépés", display: "Kijelző" },
    Strings { code: "id", title: "Sesuaikan Kecerahan", detecting: "Detecting displays…", no_displays: "Tidak ditemukan layar yang kompatibel.", refresh: "Segarkan layar", turn_off: "Matikan layar", autostart: "Luncurkan saat startup", quit: "Keluar", display: "Layar" },
    Strings { code: "it", title: "Regola luminosità", detecting: "Rilevamento schermi…", no_displays: "Nessuno schermo compatibile rilevato.", refresh: "Aggiorna schermi", turn_off: "Spegni gli schermi", autostart: "Apri all'avvio", quit: "Esci", display: "Schermo" },
    Strings { code: "ja", title: "明るさの調整", detecting: "Detecting displays…", no_displays: "対応するディスプレイが検出されませんでした。", refresh: "ディスプレイを更新", turn_off: "ディスプレイの電源を切る", autostart: "起動時に実行", quit: "終了", display: "ディスプレイ" },
    Strings { code: "ko", title: "밝기 조정", detecting: "Detecting displays…", no_displays: "호환되는 디스플레이가 감지되지 않았습니다.", refresh: "디스플레이 새로 고침", turn_off: "디스플레이 끄기", autostart: "시작 시 실행", quit: "종료", display: "디스플레이" },
    Strings { code: "lt", title: "Reguliuoti skaistį", detecting: "Aptinkami ekranai…", no_displays: "Nebuvo galima aptikti palaikomų ekranų.", refresh: "Atšviežinti ekranus", turn_off: "Išjungti ekranus", autostart: "Paleisti pajungimo metu", quit: "Išeiti", display: "Ekranas" },
    Strings { code: "nb", title: "Juster lysstyrke", detecting: "Detecting displays…", no_displays: "Fant ingen kompatible skjermer.", refresh: "Oppdater skjermer", turn_off: "Skru av skjermer", autostart: "Start ved oppstart", quit: "Avslutt", display: "Skjerm" },
    Strings { code: "nl", title: "Helderheid aanpassen", detecting: "Detecting displays…", no_displays: "Geen compatibele beeldschermen aangetroffen.", refresh: "Ververs beeldschermen", turn_off: "Schakel de beeldschermen uit", autostart: "Automatisch opstarten", quit: "Afsluiten", display: "Beeldscherm" },
    Strings { code: "pl", title: "Regulacja jasności", detecting: "Wykrywanie wyświetlaczy…", no_displays: "Nie wykryto zgodnych wyświetlaczy.", refresh: "Odśwież wyświetlacze", turn_off: "Wyłączanie wyświetlaczy", autostart: "Uruchom przy starcie systemu", quit: "Zakończ", display: "Wyświetlacz" },
    Strings { code: "pt-BR", title: "Ajustar o brilho", detecting: "Detectando telas…", no_displays: "Não foram detectados monitores compatíveis.", refresh: "Atualizar monitores", turn_off: "Desligar monitores", autostart: "Abrir ao iniciar o Windows", quit: "Sair", display: "Monitor" },
    Strings { code: "pt", title: "Ajustar o brilho", detecting: "A detetar monitores…", no_displays: "Não foram detectados monitores compatíveis.", refresh: "Atualizar monitores", turn_off: "Desligar monitores", autostart: "Abrir ao iniciar o Windows", quit: "Sair", display: "Monitor" },
    Strings { code: "ro", title: "Configurați luminozitatea", detecting: "Detecting displays…", no_displays: "Niciun monitor compatibil nu a fost detectat.", refresh: "Reîmprospătează monitoarele", turn_off: "Oprește monitoarele", autostart: "Pornește automat la deschidrea Calculatorului", quit: "Ieșire", display: "Monitor" },
    Strings { code: "ru", title: "Регулировка яркости", detecting: "Detecting displays…", no_displays: "Совместимых дисплеев не обнаружено.", refresh: "Обновить дисплеи", turn_off: "Выключить дисплеи", autostart: "Запускать при запуске системы", quit: "Выйти", display: "Дисплей" },
    Strings { code: "sk", title: "Nastavenie jasu", detecting: "Detecting displays…", no_displays: "Neboli zistené žiadne kompatibilné displeje.", refresh: "Obnoviť displeje", turn_off: "Vypnúť displeje", autostart: "Spustiť pri štarte", quit: "Ukončiť", display: "Displej" },
    Strings { code: "sv", title: "Justera ljusstyrka", detecting: "Detecting displays…", no_displays: "Inga kompatibla bildskärmar upptäcktes.", refresh: "Uppdatera bildskärmar", turn_off: "Stäng av bildskärmar", autostart: "Starta med datorn", quit: "Avsluta", display: "Bildskärm" },
    Strings { code: "ta", title: "பிரகாசத்தை சரிசெய்யவும்", detecting: "Detecting displays…", no_displays: "இணக்கமான காட்சிகள் எதுவும் கண்டறியப்படவில்லை.", refresh: "காட்சிகளைப் புதுப்பிக்கவும்", turn_off: "காட்சிகளை அணைக்கவும்", autostart: "தொடக்கத்தில் தொடங்கவும்", quit: "வெளியேறு", display: "காட்சி" },
    Strings { code: "th", title: "ปรับความสว่าง", detecting: "Detecting displays…", no_displays: "ไม่พบจอแสดงผลที่เข้ากันได้", refresh: "รีเฟรชหน้าจอ", turn_off: "ปิดหน้าจอ", autostart: "เปิดตัวเมื่อเริ่มต้น", quit: "ออก", display: "หน้าจอ" },
    Strings { code: "tr", title: "Parlaklık Ayarı", detecting: "Detecting displays…", no_displays: "Uyumlu ekran bulunamadı.", refresh: "Ekranları yenile", turn_off: "Ekranları kapat", autostart: "Başlangıçta çalıştır", quit: "Çıkış", display: "Ekran" },
    Strings { code: "uk", title: "Регулювання яскравості", detecting: "Виявлення екранів…", no_displays: "Сумісних дисплеїв не виявлено.", refresh: "Оновити дисплеї", turn_off: "Вимкнути дисплеї", autostart: "Запускати при увімкненні Windows", quit: "Вийти", display: "Дисплей" },
    Strings { code: "vi", title: "Điều chỉnh độ sáng", detecting: "Detecting displays…", no_displays: "Không phát hiện thấy màn hình tương thích.", refresh: "Làm mới màn hình", turn_off: "Tắt màn hình", autostart: "Khởi động cùng hệ thống", quit: "Thoát", display: "Màn hình" },
    Strings { code: "zh-Hant", title: "調整亮度", detecting: "正在檢測顯示器...", no_displays: "未偵測到相容的顯示器。", refresh: "重新整理顯示器清單", turn_off: "關閉顯示器", autostart: "在登入時啟動", quit: "退出", display: "顯示器" },
    Strings { code: "zh_Hans", title: "调整亮度", detecting: "正在检测显示器…", no_displays: "未检测到兼容的显示器。", refresh: "刷新显示器列表", turn_off: "关闭显示器", autostart: "开机时启动", quit: "退出", display: "显示器" },
];

#[cfg(test)]
mod tests {
    use super::*; 

    #[test]
    fn supports_all_37_languages_and_maps_common_lang_ids() {
        assert_eq!(ALL.len(), 37);
        assert_eq!(from_lang_id(0x0804).code, "zh_Hans");
        assert_eq!(from_lang_id(0x0404).code, "zh-Hant");
        assert_eq!(from_lang_id(0x0409).code, "en");
        assert_eq!(from_lang_id(0x0411).code, "ja");
        assert_eq!(from_lang_id(0x0416).code, "pt-BR");
        assert_eq!(from_lang_id(0x0816).code, "pt");
        assert_eq!(from_lang_id(0x0000).code, "en");
    }
}
