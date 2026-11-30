//! Every user-visible string of the tray and the settings window, in English and Vietnamese,
//! including a detailed description for each function (shown in the description pane when a
//! control gets focus and as a tooltip on hover).

use ramkeeper_core::i18n::Lang;
use ramkeeper_core::{format_bytes, Areas};

pub struct Tr {
    // tray menu and balloons
    pub menu_clean: &'static str,
    pub menu_auto: &'static str,
    pub menu_settings: &'static str,
    pub menu_reload: &'static str,
    pub menu_exit: &'static str,
    pub needs_admin_tip: &'static str,
    pub needs_admin_balloon: &'static str,
    pub cleaned: &'static str,
    pub cleaned_errors: &'static str,

    // settings window
    pub win_title: &'static str,
    pub tab_general: &'static str,
    pub tab_areas: &'static str,
    pub tab_programs: &'static str,
    pub tab_startup: &'static str,
    pub chk_auto: &'static str,
    pub lbl_load: &'static str,
    pub chk_interval: &'static str,
    pub lbl_minutes: &'static str,
    pub lbl_standby: &'static str,
    pub lbl_mib: &'static str,
    pub chk_freeze: &'static str,
    pub chk_idle: &'static str,
    pub chk_notify_manual: &'static str,
    pub chk_notify_auto: &'static str,
    pub lbl_language: &'static str,
    pub lang_auto: &'static str,
    pub grp_auto: &'static str,
    pub grp_manual: &'static str,
    pub freeze_note: &'static str,
    pub lbl_protected: &'static str,
    pub lbl_timer: &'static str,
    pub chk_start: &'static str,
    pub chk_nouac: &'static str,
    pub grp_status: &'static str,
    pub btn_optimize: &'static str,
    pub btn_save: &'static str,
    pub btn_cancel: &'static str,
    pub grp_desc: &'static str,

    // descriptions
    pub desc_intro: &'static str,
    pub desc_auto: &'static str,
    pub desc_load: &'static str,
    pub desc_interval: &'static str,
    pub desc_standby: &'static str,
    pub desc_freeze: &'static str,
    pub desc_idle: &'static str,
    pub desc_notify_manual: &'static str,
    pub desc_notify_auto: &'static str,
    pub desc_language: &'static str,
    pub desc_protected: &'static str,
    pub desc_timer: &'static str,
    pub desc_start: &'static str,
    pub desc_nouac: &'static str,
    pub desc_optimize: &'static str,
    pub desc_save: &'static str,

    // dialogs
    pub optimize_title: &'static str,
    pub optimize_failed: &'static str,
    pub save_failed: &'static str,
    pub startup_problems: &'static str,
    pub err_unprotected: &'static str,
    pub err_not_elevated: &'static str,
    pub err_task_failed: &'static str,
    pub err_runkey_failed: &'static str,

    // startup status labels
    pub st_program: &'static str,
    pub st_protected: &'static str,
    pub st_elevated: &'static str,
    pub st_runkey: &'static str,
    pub st_task: &'static str,
    pub yes: &'static str,
    pub no: &'static str,
    pub present: &'static str,
    pub absent: &'static str,
    pub st_hint: &'static str,
}

pub fn tr(lang: Lang) -> &'static Tr {
    match lang {
        Lang::En => &EN,
        Lang::Vi => &VI,
    }
}

static EN: Tr = Tr {
    menu_clean: "Clean now",
    menu_auto: "Auto-clean",
    menu_settings: "Settings...",
    menu_reload: "Reload settings file",
    menu_exit: "Exit",
    needs_admin_tip: "RAM cleaning needs administrator rights",
    needs_admin_balloon: "Cleaning needs administrator rights. Restart ramkeeper-tray and accept the UAC prompt.",
    cleaned: "Cleaned",
    cleaned_errors: "Cleaned with errors",

    win_title: "ramkeeper settings",
    tab_general: "General",
    tab_areas: "Memory areas",
    tab_programs: "Programs",
    tab_startup: "Startup",
    chk_auto: "Enable automatic cleaning",
    lbl_load: "Clean when memory use reaches",
    chk_interval: "Also clean every",
    lbl_minutes: "minutes",
    lbl_standby: "Purge low-priority cache above",
    lbl_mib: "MiB (0 = off)",
    chk_freeze: "Allow standby list and modified page list in automatic cleaning (can freeze the PC)",
    chk_idle: "Trim idle background programs when cleaning (never the program in use or its siblings)",
    chk_notify_manual: "Show a notification after \"Clean now\"",
    chk_notify_auto: "Show a notification after automatic cleaning (at most one every 10 minutes)",
    lbl_language: "Language",
    lang_auto: "Auto (follow Windows)",
    grp_auto: "Automatic cleaning areas",
    grp_manual: "Manual cleaning areas",
    freeze_note: "* can stall the machine while pages are read back in.",
    lbl_protected: "Protected programs (comma separated, never trimmed one by one):",
    lbl_timer: "Programs not allowed to raise the system timer (comma separated):",
    chk_start: "Start with Windows (minimized)",
    chk_nouac: "Also skip the UAC prompt at sign-in (elevated task)",
    grp_status: "Current state",
    btn_optimize: "Optimize for this PC",
    btn_save: "Save",
    btn_cancel: "Cancel",
    grp_desc: "What this does",

    desc_intro: "Click or hover over any option to see exactly what it does. Nothing is changed until you press Save.",
    desc_auto: "Lets the tray clean memory by itself. It acts when memory use reaches the limit below, or on the periodic timer if enabled, and waits at least 30 seconds between two automatic cleanings so it can never loop. Turn off if you only want manual cleaning.",
    desc_load: "Share of physical RAM in use (used / total) at which automatic cleaning starts. Lower means it starts earlier and runs more often; higher means it rarely runs. About 85-93% suits most PCs; the Optimize button picks a value from your RAM size. Valid range 1-100.",
    desc_interval: "Also cleans on a fixed schedule even when memory is fine. Usually unnecessary, because Windows already manages memory; leave it off unless you want regular housekeeping. Range 1-1440 minutes.",
    desc_standby: "Windows keeps recently used data in a 'standby' cache. When the least valuable part of it (priority 0) grows beyond this size, only that part is released, which is cheap and safe. Set 0 to disable this trigger.",
    desc_freeze: "Lets automatic cleaning also purge the whole standby list and the modified page list. These can freeze the computer for several seconds while data is read back from disk. Strongly recommended to leave off.",
    desc_idle: "When memory is cleaned, also shrinks the working set of programs that are idle in the background (measured over a few seconds of CPU use). The program you are using, other processes with the same name, system processes and protected programs are never touched. Trimmed programs simply read back what they need when you return to them.",
    desc_notify_manual: "Shows a balloon with the result when you start a cleaning yourself (menu or double-click on the icon). On by default because you asked for it and want to see it happen.",
    desc_notify_auto: "Shows a balloon after a cleaning the program started by itself. Off by default: automatic cleanings are routine and a message every time is noise. When on, balloons are still limited to one every 10 minutes, and an automatic cleaning that fails is reported at most once every 10 minutes even when this is off. Every cleaning is recorded in the activity log (ramkeeper log).",
    desc_language: "Language of this window, the tray menu and notifications. 'Auto' follows your Windows display language and regional format. Takes effect when you press Save.",
    desc_protected: "Image names of programs that must never be trimmed one by one, separated by commas, for example: steam, parsec, obs64. Use it for games, capture tools, remote-desktop hosts and video editors, which would otherwise stutter while they read memory back in.",
    desc_timer: "Windows 11 lets ramkeeper tell the system to ignore a program's request to raise the system timer to 1 ms. That cuts constant CPU wake-ups and saves battery and heat. List programs that do not need precise timing, for example: lark, surfshark. Avoid video-call, music and capture apps. Re-applied about every minute because the flag is lost when a program restarts.",
    desc_start: "Starts ramkeeper-tray minimized in the notification area every time you sign in to Windows, by adding a Run entry for your account (no administrator rights needed). Because cleaning needs administrator rights, Windows shows a UAC prompt at every sign-in unless you also enable the option below.",
    desc_nouac: "Removes that UAC prompt: the Run entry then starts an elevated scheduled task. Only offered when ramkeeper-tray.exe sits in a folder ordinary programs cannot write to (for example C:\\Program Files\\ramkeeper), because an elevated task could otherwise be hijacked by swapping the file. Creating it needs administrator rights (the tray must be running elevated).",
    desc_optimize: "Fills every option with values sized for this PC (installed RAM, programs running right now) and explains each choice in a message box. Nothing is saved until you press Save.",
    desc_save: "Saves the settings file, applies the language and start-up choices, and closes this window.",

    optimize_title: "Recommended for this PC",
    optimize_failed: "Could not read the machine configuration",
    save_failed: "Could not save the settings",
    startup_problems: "Settings were saved, but some start-up changes could not be applied:",
    err_unprotected: "The elevated task was not created: ramkeeper-tray.exe is not in a protected folder (such as C:\\Program Files). Copy the program there and start it from that location, then try again. The Run entry works and will show a UAC prompt at sign-in.",
    err_not_elevated: "The elevated task was not created: creating it needs administrator rights. Restart ramkeeper-tray, accept the UAC prompt and try again.",
    err_task_failed: "The scheduled task could not be changed",
    err_runkey_failed: "The Run entry could not be changed",

    st_program: "Program",
    st_protected: "In a protected folder",
    st_elevated: "Running as administrator",
    st_runkey: "Run entry (start at sign-in)",
    st_task: "Elevated task (no UAC prompt)",
    yes: "yes",
    no: "no",
    present: "present",
    absent: "absent",
    st_hint: "Both options can be removed here at any time by clearing the checkboxes and pressing Save.",
};

static VI: Tr = Tr {
    menu_clean: "Dọn ngay",
    menu_auto: "Tự động dọn",
    menu_settings: "Cài đặt...",
    menu_reload: "Nạp lại file cài đặt",
    menu_exit: "Thoát",
    needs_admin_tip: "Dọn RAM cần quyền quản trị",
    needs_admin_balloon: "Việc dọn cần quyền quản trị. Hãy khởi động lại ramkeeper-tray và chấp nhận hộp thoại UAC.",
    cleaned: "Đã dọn",
    cleaned_errors: "Đã dọn nhưng có lỗi",

    win_title: "Cài đặt ramkeeper",
    tab_general: "Chung",
    tab_areas: "Vùng bộ nhớ",
    tab_programs: "Chương trình",
    tab_startup: "Khởi động",
    chk_auto: "Bật tự động dọn bộ nhớ",
    lbl_load: "Dọn khi mức dùng bộ nhớ đạt",
    chk_interval: "Đồng thời dọn mỗi",
    lbl_minutes: "phút",
    lbl_standby: "Xả bộ nhớ đệm ưu tiên thấp khi vượt",
    lbl_mib: "MiB (0 = tắt)",
    chk_freeze: "Cho phép dùng standby list và modified page list khi tự động dọn (có thể làm máy đứng)",
    chk_idle: "Thu hẹp các chương trình nền đang rảnh khi dọn (không bao giờ đụng chương trình đang dùng hay cùng tên)",
    chk_notify_manual: "Hiện thông báo sau khi bấm \"Dọn ngay\"",
    chk_notify_auto: "Hiện thông báo sau khi tự động dọn (tối đa 10 phút một lần)",
    lbl_language: "Ngôn ngữ",
    lang_auto: "Tự động (theo Windows)",
    grp_auto: "Vùng nhớ khi tự động dọn",
    grp_manual: "Vùng nhớ khi dọn thủ công",
    freeze_note: "* có thể làm máy khựng trong lúc các trang được đọc lại.",
    lbl_protected: "Chương trình được bảo vệ (cách nhau bằng dấu phẩy, không bao giờ bị thu hẹp riêng lẻ):",
    lbl_timer: "Chương trình không được nâng timer hệ thống (cách nhau bằng dấu phẩy):",
    chk_start: "Khởi động cùng Windows (thu nhỏ)",
    chk_nouac: "Đồng thời bỏ hộp thoại UAC khi đăng nhập (tác vụ quyền cao)",
    grp_status: "Trạng thái hiện tại",
    btn_optimize: "Tối ưu cho máy này",
    btn_save: "Lưu",
    btn_cancel: "Hủy",
    grp_desc: "Chức năng này làm gì",

    desc_intro: "Bấm hoặc rê chuột vào bất kỳ tùy chọn nào để xem chính xác nó làm gì. Không có gì thay đổi cho tới khi bạn bấm Lưu.",
    desc_auto: "Cho phép tray tự dọn bộ nhớ. Nó hoạt động khi mức dùng bộ nhớ đạt giới hạn bên dưới, hoặc theo chu kỳ nếu bạn bật, và luôn chờ ít nhất 30 giây giữa hai lần dọn tự động nên không thể lặp vô hạn. Hãy tắt nếu bạn chỉ muốn dọn thủ công.",
    desc_load: "Tỷ lệ RAM vật lý đang dùng (đã dùng / tổng) tại đó việc tự động dọn bắt đầu. Thấp hơn nghĩa là bắt đầu sớm và chạy thường xuyên hơn; cao hơn nghĩa là hiếm khi chạy. Khoảng 85-93% phù hợp với đa số máy; nút Tối ưu sẽ chọn giá trị theo dung lượng RAM của bạn. Phạm vi hợp lệ 1-100.",
    desc_interval: "Dọn thêm theo lịch cố định kể cả khi bộ nhớ vẫn ổn. Thường không cần thiết vì Windows đã tự quản lý bộ nhớ; nên để tắt trừ khi bạn muốn dọn định kỳ. Phạm vi 1-1440 phút.",
    desc_standby: "Windows giữ dữ liệu vừa dùng trong bộ nhớ đệm 'standby'. Khi phần ít giá trị nhất của nó (ưu tiên 0) lớn hơn mức này, chỉ phần đó được xả, việc này rẻ và an toàn. Đặt 0 để tắt điều kiện này.",
    desc_freeze: "Cho phép tự động dọn xả cả standby list lẫn modified page list. Hai vùng này có thể làm máy đứng vài giây trong lúc dữ liệu được đọc lại từ đĩa. Rất khuyến nghị để tắt.",
    desc_idle: "Khi dọn bộ nhớ, đồng thời thu hẹp working set của các chương trình nền đang rảnh (đo bằng mức dùng CPU trong vài giây). Chương trình bạn đang dùng, các tiến trình cùng tên, tiến trình hệ thống và chương trình được bảo vệ không bao giờ bị đụng tới. Chương trình bị thu hẹp chỉ đơn giản đọc lại phần cần thiết khi bạn quay lại.",
    desc_notify_manual: "Hiện bóng thông báo kèm kết quả khi chính bạn bắt đầu một lần dọn (menu hoặc bấm đúp vào icon). Bật mặc định vì bạn chủ động yêu cầu và muốn thấy nó xảy ra.",
    desc_notify_auto: "Hiện bóng thông báo sau lần dọn do chương trình tự bắt đầu. Tắt mặc định: tự động dọn là việc thường lệ, báo mỗi lần chỉ gây phiền. Khi bật, thông báo vẫn bị giới hạn tối đa 10 phút một lần, và một lần tự động dọn bị lỗi chỉ được báo tối đa 10 phút một lần kể cả khi ô này tắt. Mọi lần dọn đều được ghi vào nhật ký hoạt động (lệnh ramkeeper log).",
    desc_language: "Ngôn ngữ của cửa sổ này, menu tray và thông báo. 'Tự động' theo ngôn ngữ hiển thị và định dạng vùng của Windows. Có hiệu lực khi bạn bấm Lưu.",
    desc_protected: "Tên file chạy của các chương trình không bao giờ bị thu hẹp riêng lẻ, cách nhau bằng dấu phẩy, ví dụ: steam, parsec, obs64. Dùng cho game, công cụ quay màn hình, máy chủ điều khiển từ xa và phần mềm dựng phim, vì nếu không chúng sẽ bị khựng khi đọc lại bộ nhớ.",
    desc_timer: "Windows 11 cho phép ramkeeper yêu cầu hệ thống bỏ qua đề nghị nâng timer lên 1 ms của một chương trình. Việc đó giảm số lần CPU bị đánh thức liên tục, tiết kiệm pin và giảm nhiệt. Hãy liệt kê chương trình không cần độ chính xác thời gian, ví dụ: lark, surfshark. Tránh ứng dụng gọi video, nhạc và quay màn hình. Được áp lại khoảng mỗi phút vì cờ mất khi chương trình khởi động lại.",
    desc_start: "Khởi động ramkeeper-tray ở chế độ thu nhỏ trong khay hệ thống mỗi lần bạn đăng nhập Windows, bằng cách thêm một mục Run cho tài khoản của bạn (không cần quyền quản trị). Vì việc dọn cần quyền quản trị nên Windows hiện hộp thoại UAC ở mỗi lần đăng nhập, trừ khi bạn bật thêm tùy chọn bên dưới.",
    desc_nouac: "Bỏ hộp thoại UAC đó: mục Run khi đó sẽ khởi động một tác vụ lên lịch quyền cao. Chỉ cho phép khi ramkeeper-tray.exe nằm trong thư mục mà chương trình thường không ghi được (ví dụ C:\\Program Files\\ramkeeper), vì nếu không, tác vụ quyền cao có thể bị chiếm quyền bằng cách thay file. Tạo tác vụ cần quyền quản trị (tray phải đang chạy ở quyền cao).",
    desc_optimize: "Điền mọi tùy chọn bằng giá trị phù hợp với máy này (dung lượng RAM, các chương trình đang chạy) và giải thích từng lựa chọn trong một hộp thoại. Không có gì được lưu cho tới khi bạn bấm Lưu.",
    desc_save: "Lưu file cài đặt, áp dụng ngôn ngữ và lựa chọn khởi động, rồi đóng cửa sổ này.",

    optimize_title: "Gợi ý cho máy này",
    optimize_failed: "Không đọc được cấu hình máy",
    save_failed: "Không lưu được cài đặt",
    startup_problems: "Đã lưu cài đặt, nhưng một số thay đổi khởi động chưa áp dụng được:",
    err_unprotected: "Chưa tạo tác vụ quyền cao: ramkeeper-tray.exe không nằm trong thư mục được bảo vệ (như C:\\Program Files). Hãy chép chương trình vào đó, chạy từ vị trí đó rồi thử lại. Mục Run vẫn hoạt động và sẽ hiện hộp thoại UAC khi đăng nhập.",
    err_not_elevated: "Chưa tạo tác vụ quyền cao: việc tạo cần quyền quản trị. Hãy khởi động lại ramkeeper-tray, chấp nhận hộp thoại UAC rồi thử lại.",
    err_task_failed: "Không thay đổi được tác vụ lên lịch",
    err_runkey_failed: "Không thay đổi được mục Run",

    st_program: "Chương trình",
    st_protected: "Nằm trong thư mục được bảo vệ",
    st_elevated: "Đang chạy với quyền quản trị",
    st_runkey: "Mục Run (khởi động khi đăng nhập)",
    st_task: "Tác vụ quyền cao (không hỏi UAC)",
    yes: "có",
    no: "không",
    present: "đã có",
    absent: "chưa có",
    st_hint: "Có thể gỡ cả hai tùy chọn bất cứ lúc nào bằng cách bỏ chọn rồi bấm Lưu.",
};

/// Display name of a memory area.
pub fn area_name(lang: Lang, a: Areas) -> &'static str {
    match a {
        Areas::WORKING_SET => lang.pick("Working set", "Working set (bộ nhớ đang dùng)"),
        Areas::SYSTEM_FILE_CACHE => lang.pick("System file cache", "Bộ đệm file hệ thống"),
        Areas::MODIFIED_FILE_CACHE => lang.pick("Modified file cache", "Dữ liệu file chờ ghi"),
        Areas::MODIFIED_LIST => lang.pick("Modified page list *", "Modified page list *"),
        Areas::STANDBY_LIST => lang.pick("Standby list *", "Standby list *"),
        Areas::STANDBY_LOW_PRIORITY => lang.pick("Standby list (priority 0)", "Standby list (ưu tiên 0)"),
        Areas::REGISTRY_CACHE => lang.pick("Registry cache", "Bộ đệm registry"),
        Areas::COMBINE_LISTS => lang.pick("Combine memory lists", "Gộp các trang trùng nhau"),
        _ => "",
    }
}

/// Detailed description of what cleaning an area does and what it risks.
pub fn area_desc(lang: Lang, a: Areas) -> &'static str {
    match a {
        Areas::WORKING_SET => lang.pick(
            "Tells Windows to move the memory pages that programs are currently using to the standby cache. Memory counted as 'used' drops at once, but each program must read its pages back when it touches them again, which can cause short stutters. Use sparingly; automatic cleaning does not use it by default. Idle-program trimming is the gentler alternative.",
            "Yêu cầu Windows đưa các trang bộ nhớ mà chương trình đang dùng sang bộ nhớ đệm standby. Bộ nhớ tính là 'đang dùng' giảm ngay, nhưng mỗi chương trình phải đọc lại các trang khi chạm tới chúng, có thể gây khựng ngắn. Nên dùng hạn chế; tự động dọn mặc định không dùng vùng này. Thu hẹp chương trình nền rảnh là lựa chọn nhẹ nhàng hơn.",
        ),
        Areas::SYSTEM_FILE_CACHE => lang.pick(
            "Shrinks the cache Windows keeps of recently read files. Safe: files are simply read from disk again when needed, so the first access afterwards can be slightly slower.",
            "Thu nhỏ bộ đệm Windows giữ cho các file vừa đọc. An toàn: file chỉ đơn giản được đọc lại từ đĩa khi cần, nên lần truy cập đầu tiên sau đó có thể chậm hơn một chút.",
        ),
        Areas::MODIFIED_FILE_CACHE => lang.pick(
            "Writes pending file data of every local fixed drive to disk (removable and network drives are skipped). Causes a short burst of disk writes; useful before unplugging a drive or when much unsaved data has piled up. Frees little memory.",
            "Ghi dữ liệu file đang chờ ghi của mọi ổ cố định cục bộ xuống đĩa (bỏ qua ổ tháo rời và ổ mạng). Gây một đợt ghi đĩa ngắn; hữu ích trước khi rút ổ hoặc khi tích tụ nhiều dữ liệu chưa ghi. Giải phóng rất ít bộ nhớ.",
        ),
        Areas::MODIFIED_LIST => lang.pick(
            "Writes pages that were changed but not yet saved to the paging file or disk. Marked * because it can stall the computer for a while. Leave off for automatic cleaning.",
            "Ghi các trang đã bị thay đổi nhưng chưa được lưu vào pagefile hay đĩa. Có dấu * vì có thể làm máy khựng một lúc. Nên tắt khi tự động dọn.",
        ),
        Areas::STANDBY_LIST => lang.pick(
            "Drops ALL cached pages (programs and files) that Windows keeps ready for reuse. Everything must be read from disk again afterwards and the PC can freeze for a while. Marked *; avoid it in automatic cleaning.",
            "Bỏ TOÀN BỘ các trang bộ nhớ đệm (chương trình và file) mà Windows giữ sẵn để dùng lại. Sau đó mọi thứ phải đọc lại từ đĩa và máy có thể đứng một lúc. Có dấu *; tránh dùng khi tự động dọn.",
        ),
        Areas::STANDBY_LOW_PRIORITY => lang.pick(
            "Drops only the least valuable cached pages (priority 0). Cheap and safe: Windows would reuse these first anyway.",
            "Chỉ bỏ các trang đệm ít giá trị nhất (ưu tiên 0). Rẻ và an toàn: Windows vốn cũng dùng lại các trang này đầu tiên.",
        ),
        Areas::REGISTRY_CACHE => lang.pick(
            "Asks Windows to write back and release memory used to cache registry data (Windows 8.1 and later). Safe, with a small effect.",
            "Yêu cầu Windows ghi lại và giải phóng bộ nhớ dùng để đệm dữ liệu registry (Windows 8.1 trở lên). An toàn, hiệu quả nhỏ.",
        ),
        Areas::COMBINE_LISTS => lang.pick(
            "Merges identical memory pages across programs to save RAM (Windows 10 and later). Can free hundreds of MB, but costs a couple of seconds of CPU and the saving fades as programs change their data.",
            "Gộp các trang bộ nhớ giống hệt nhau giữa các chương trình để tiết kiệm RAM (Windows 10 trở lên). Có thể giải phóng hàng trăm MB nhưng tốn vài giây CPU và phần tiết kiệm mất dần khi chương trình thay đổi dữ liệu.",
        ),
        _ => "",
    }
}

/// Tooltip of the tray icon.
pub fn tooltip(lang: Lang, percent: u32, available: u64, standby: Option<u64>, auto: bool) -> String {
    let mut s = match lang {
        Lang::En => format!("RAM {percent}% - available {}", format_bytes(available)),
        Lang::Vi => format!("RAM {percent}% - còn trống {}", format_bytes(available)),
    };
    if let Some(sb) = standby {
        s.push_str(&match lang {
            Lang::En => format!("\r\nstandby cache {}", format_bytes(sb)),
            Lang::Vi => format!("\r\nbộ đệm standby {}", format_bytes(sb)),
        });
    }
    s.push_str(match (lang, auto) {
        (Lang::En, true) => "\r\nauto-clean on",
        (Lang::En, false) => "\r\nauto-clean off",
        (Lang::Vi, true) => "\r\ntự động dọn: bật",
        (Lang::Vi, false) => "\r\ntự động dọn: tắt",
    });
    s
}

/// Balloon shown after a cleaning. "Available" includes reusable cache, so it is not memory freed.
pub fn cleaned_balloon(lang: Lang, ok: bool, gained: u64) -> String {
    let t = tr(lang);
    let head = if ok { t.cleaned } else { t.cleaned_errors };
    match lang {
        Lang::En => format!("{head} - available memory +{} (mostly reusable cache)", format_bytes(gained)),
        Lang::Vi => format!("{head} - bộ nhớ còn trống +{} (phần lớn là bộ đệm tái dụng được)", format_bytes(gained)),
    }
}

/// Balloon when the settings file exists but could not be used.
pub fn settings_unreadable(lang: Lang, error: &str) -> String {
    match lang {
        Lang::En => format!("The settings file could not be read ({error}). Defaults are in use for now; if you save, the old file is kept as ramkeeper.ini.bak."),
        Lang::Vi => format!("Không đọc được file cài đặt ({error}). Tạm dùng mặc định; nếu bạn lưu, file cũ sẽ được giữ thành ramkeeper.ini.bak."),
    }
}

/// Balloon when a change (such as the Auto-clean toggle) could not be saved.
pub fn save_failed_balloon(lang: Lang, error: &str) -> String {
    format!("{}: {error}", tr(lang).save_failed)
}

/// Balloon after the first run tuned the settings for this PC.
pub fn first_run_balloon(lang: Lang, ram: u64, percent: u32, protected: usize) -> String {
    match lang {
        Lang::En => format!("Settings tuned for this PC ({} RAM): clean at {percent}%, protect {protected} program(s). Open Settings to review.", format_bytes(ram)),
        Lang::Vi => format!("Đã tối ưu cài đặt cho máy này ({} RAM): dọn khi đạt {percent}%, bảo vệ {protected} chương trình. Mở Cài đặt để xem lại.", format_bytes(ram)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_area_has_both_names_and_a_real_description() {
        for l in [Lang::En, Lang::Vi] {
            for a in Areas::ORDER {
                assert!(!area_name(l, a).is_empty(), "{a:?} name");
                assert!(area_desc(l, a).len() > 60, "{a:?} description too short");
            }
        }
        for a in Areas::ORDER {
            assert_ne!(area_desc(Lang::En, a), area_desc(Lang::Vi, a));
        }
    }

    #[test]
    fn vietnamese_table_is_actually_translated() {
        let (en, vi) = (tr(Lang::En), tr(Lang::Vi));
        for (e, v) in [
            (en.menu_clean, vi.menu_clean),
            (en.chk_start, vi.chk_start),
            (en.desc_start, vi.desc_start),
            (en.desc_nouac, vi.desc_nouac),
            (en.desc_timer, vi.desc_timer),
            (en.err_unprotected, vi.err_unprotected),
            (en.st_hint, vi.st_hint),
        ] {
            assert!(!e.is_empty() && !v.is_empty() && e != v);
        }
        assert_eq!(vi.chk_start, "Khởi động cùng Windows (thu nhỏ)");
    }

    #[test]
    fn descriptions_name_the_protected_folder_requirement() {
        assert!(tr(Lang::En).desc_nouac.contains("Program Files"));
        assert!(tr(Lang::Vi).desc_nouac.contains("Program Files"));
    }

    #[test]
    fn tooltip_and_balloons_follow_the_language() {
        assert!(tooltip(Lang::Vi, 50, 1 << 30, Some(1 << 30), true).contains("tự động dọn: bật"));
        assert!(tooltip(Lang::En, 50, 1 << 30, None, false).contains("auto-clean off"));
        assert!(cleaned_balloon(Lang::Vi, true, 1 << 20).contains("Đã dọn"));
        assert!(cleaned_balloon(Lang::En, false, 1 << 20).contains("Cleaned with errors"));
        assert!(first_run_balloon(Lang::Vi, 24 << 30, 90, 2).contains("Đã tối ưu"));
        assert!(settings_unreadable(Lang::Vi, "x").contains("ramkeeper.ini.bak") && settings_unreadable(Lang::En, "x").contains("ramkeeper.ini.bak"));
        assert!(save_failed_balloon(Lang::Vi, "disk full").contains("Không lưu được cài đặt: disk full"));
    }
}
