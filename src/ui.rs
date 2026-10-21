use std::{
    collections::HashMap,
    iter::FromIterator,
    sync::{Arc, Mutex},
};

use sciter::Value;

use hbb_common::{
    allow_err,
    config::{LocalConfig, PeerConfig},
    log,
};

#[cfg(not(feature = "flutter"))]
use crate::ui_session_interface::Session;
use crate::{common::get_app_name, ipc, ui_interface::*};

mod cm;
#[cfg(feature = "inline")]
pub mod inline;
pub mod remote;

#[allow(dead_code)]
type Status = (i32, bool, i64, String);

lazy_static::lazy_static! {
    // stupid workaround for https://sciter.com/forums/topic/crash-on-latest-tis-mac-sdk-sometimes/
    static ref STUPID_VALUES: Mutex<Vec<Arc<Vec<Value>>>> = Default::default();
}

#[cfg(not(feature = "flutter"))]
lazy_static::lazy_static! {
    pub static ref CUR_SESSION: Arc<Mutex<Option<Session<remote::SciterHandler>>>> = Default::default();
}

struct UIHostHandler;

pub fn start(args: &mut [String]) {
    #[cfg(target_os = "macos")]
    crate::platform::delegate::show_dock();
    #[cfg(all(target_os = "linux", feature = "inline"))]
    {
        let app_dir = std::env::var("APPDIR").unwrap_or("".to_string());
        let mut so_path = "/usr/share/rustdesk/libsciter-gtk.so".to_owned();
        for (prefix, dir) in [
            ("", "/usr"),
            ("", "/app"),
            (&app_dir, "/usr"),
            (&app_dir, "/app"),
        ]
        .iter()
        {
            let path = format!("{prefix}{dir}/share/rustdesk/libsciter-gtk.so");
            if std::path::Path::new(&path).exists() {
                so_path = path;
                break;
            }
        }
        sciter::set_library(&so_path).ok();
    }
    #[cfg(windows)]
    // Check if there is a sciter.dll nearby.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sciter_dll_path = parent.join("sciter.dll");
            if sciter_dll_path.exists() {
                // Try to set the sciter dll.
                let p = sciter_dll_path.to_string_lossy().to_string();
                log::debug!("Found dll:{}, \n {:?}", p, sciter::set_library(&p));
            }
        }
    }
    // https://github.com/c-smile/sciter-sdk/blob/master/include/sciter-x-types.h
    // https://github.com/rustdesk/rustdesk/issues/132#issuecomment-886069737
    #[cfg(windows)]
    allow_err!(sciter::set_options(sciter::RuntimeOptions::GfxLayer(
        sciter::GFX_LAYER::WARP
    )));
    use sciter::SCRIPT_RUNTIME_FEATURES::*;
    allow_err!(sciter::set_options(sciter::RuntimeOptions::ScriptFeatures(
        ALLOW_FILE_IO as u8 | ALLOW_SOCKET_IO as u8 | ALLOW_EVAL as u8 | ALLOW_SYSINFO as u8
    )));
    let mut frame = sciter::WindowBuilder::main_window().create();
    #[cfg(windows)]
    allow_err!(sciter::set_options(sciter::RuntimeOptions::UxTheming(true)));
    frame.set_title(&crate::get_app_name());
    #[cfg(target_os = "macos")]
    crate::platform::delegate::make_menubar(frame.get_host(), args.is_empty());
    #[cfg(windows)]
    crate::platform::try_set_window_foreground(frame.get_hwnd() as _);
    let page;
    if args.len() > 1 && args[0] == "--play" {
        args[0] = "--connect".to_owned();
        let path: std::path::PathBuf = (&args[1]).into();
        let id = path
            .file_stem()
            .map(|p| p.to_str().unwrap_or(""))
            .unwrap_or("")
            .to_owned();
        args[1] = id;
    }
    if args.is_empty() {
        std::thread::spawn(move || check_zombie());
        crate::common::check_software_update();
        frame.event_handler(UI {});
        frame.sciter_handler(UIHostHandler {});
        page = "index.html";
        // Start pulse audio local server.
        #[cfg(target_os = "linux")]
        std::thread::spawn(crate::ipc::start_pa);
    } else if args[0] == "--install" {
        frame.event_handler(UI {});
        frame.sciter_handler(UIHostHandler {});
        page = "install.html";
    } else if args[0] == "--cm" {
        frame.register_behavior("connection-manager", move || {
            Box::new(cm::SciterConnectionManager::new())
        });
        page = "cm.html";
        *cm::HIDE_CM.lock().unwrap() = crate::ipc::get_config("hide_cm")
            .ok()
            .flatten()
            .unwrap_or_default()
            == "true";
    } else if (args[0] == "--connect"
        || args[0] == "--file-transfer"
        || args[0] == "--port-forward"
        || args[0] == "--rdp")
        && args.len() > 1
    {
        #[cfg(windows)]
        {
            let hw = frame.get_host().get_hwnd();
            crate::platform::windows::enable_lowlevel_keyboard(hw as _);
        }
        let mut iter = args.iter();
        let Some(cmd) = iter.next() else {
            log::error!("Failed to get cmd arg");
            return;
        };
        let cmd = cmd.to_owned();
        let Some(id) = iter.next() else {
            log::error!("Failed to get id arg");
            return;
        };
        let id = id.to_owned();
        let pass = iter.next().unwrap_or(&"".to_owned()).clone();
        let args: Vec<String> = iter.map(|x| x.clone()).collect();
        frame.set_title(&id);
        frame.register_behavior("native-remote", move || {
            let handler =
                remote::SciterSession::new(cmd.clone(), id.clone(), pass.clone(), args.clone());
            #[cfg(not(feature = "flutter"))]
            {
                *CUR_SESSION.lock().unwrap() = Some(handler.inner());
            }
            Box::new(handler)
        });
        page = "remote.html";
    } else {
        log::error!("Wrong command: {:?}", args);
        return;
    }
    #[cfg(feature = "inline")]
    {
        let html = if page == "index.html" {
            inline::get_index()
        } else if page == "cm.html" {
            inline::get_cm()
        } else if page == "install.html" {
            inline::get_install()
        } else {
            inline::get_remote()
        };
        frame.load_html(html.as_bytes(), Some(page));
    }
    #[cfg(not(feature = "inline"))]
    frame.load_file(&format!(
        "file://{}/src/ui/{}",
        std::env::current_dir()
            .map(|c| c.display().to_string())
            .unwrap_or("".to_owned()),
        page
    ));
    let hide_cm = *cm::HIDE_CM.lock().unwrap();
    if !args.is_empty() && args[0] == "--cm" && hide_cm {
        // run_app calls expand(show) + run_loop, we use collapse(hide) + run_loop instead to create a hidden window
        frame.collapse(true);
        frame.run_loop();
        return;
    }
    frame.run_app();
}

struct UI {}

impl UI {
    fn recent_sessions_updated(&self) -> bool {
        recent_sessions_updated()
    }

    fn get_id(&self) -> String {
        ipc::get_id()
    }

    fn temporary_password(&mut self) -> String {
        temporary_password()
    }

    fn update_temporary_password(&self) {
        update_temporary_password()
    }

    fn set_permanent_password(&self, password: String) {
        let _ = set_permanent_password_with_result(password);
    }

    fn is_local_permanent_password_set(&self) -> bool {
        is_local_permanent_password_set()
    }

    fn is_permanent_password_set(&self) -> bool {
        is_permanent_password_set()
    }

    fn get_remote_id(&mut self) -> String {
        LocalConfig::get_remote_id()
    }

    fn set_remote_id(&mut self, id: String) {
        LocalConfig::set_remote_id(&id);
    }

    fn goto_install(&mut self) {
        goto_install();
    }

    fn install_me(&mut self, _options: String, _path: String) {
        install_me(_options, _path, false, false);
    }

    fn update_me(&self, _path: String) {
        update_me(_path);
    }

    fn run_without_install(&self) {
        run_without_install();
    }

    fn show_run_without_install(&self) -> bool {
        show_run_without_install()
    }

    fn get_license(&self) -> String {
        get_license()
    }

    fn get_option(&self, key: String) -> String {
        get_option(key)
    }

    fn get_local_option(&self, key: String) -> String {
        get_local_option(key)
    }

    fn set_local_option(&self, key: String, value: String) {
        set_local_option(key, value);
    }

    fn peer_has_password(&self, id: String) -> bool {
        peer_has_password(id)
    }

    fn forget_password(&self, id: String) {
        forget_password(id)
    }

    fn get_peer_option(&self, id: String, name: String) -> String {
        get_peer_option(id, name)
    }

    fn set_peer_option(&self, id: String, name: String, value: String) {
        set_peer_option(id, name, value)
    }

    fn using_public_server(&self) -> bool {
        crate::using_public_server()
    }

    fn is_incoming_only(&self) -> bool {
        hbb_common::config::is_incoming_only()
    }

    pub fn is_outgoing_only(&self) -> bool {
        hbb_common::config::is_outgoing_only()
    }

    pub fn is_custom_client(&self) -> bool {
        crate::common::is_custom_client()
    }

    pub fn is_disable_settings(&self) -> bool {
        hbb_common::config::is_disable_settings()
    }

    pub fn is_disable_account(&self) -> bool {
        hbb_common::config::is_disable_account()
    }

    pub fn is_disable_installation(&self) -> bool {
        hbb_common::config::is_disable_installation()
    }

    pub fn is_disable_ab(&self) -> bool {
        hbb_common::config::is_disable_ab()
    }

    fn get_options(&self) -> Value {
        let hashmap: HashMap<String, String> =
            serde_json::from_str(&get_options()).unwrap_or_default();
        let mut m = Value::map();
        for (k, v) in hashmap {
            m.set_item(k, v);
        }
        m
    }

    fn test_if_valid_server(&self, host: String, test_with_proxy: bool) -> String {
        test_if_valid_server(host, test_with_proxy)
    }

    fn get_sound_inputs(&self) -> Value {
        Value::from_iter(get_sound_inputs())
    }

    fn set_options(&self, v: Value) {
        let mut m = HashMap::new();
        for (k, v) in v.items() {
            if let Some(k) = k.as_string() {
                if let Some(v) = v.as_string() {
                    if !v.is_empty() {
                        m.insert(k, v);
                    }
                }
            }
        }
        set_options(m);
    }

    fn set_option(&self, key: String, value: String) {
        set_option(key, value);
    }

    fn install_path(&mut self) -> String {
        install_path()
    }

    fn install_options(&self) -> String {
        install_options()
    }

    fn get_socks(&self) -> Value {
        Value::from_iter(get_socks())
    }

    fn set_socks(&self, proxy: String, username: String, password: String) {
        set_socks(proxy, username, password)
    }

    fn is_installed(&self) -> bool {
        is_installed()
    }

    fn get_supported_privacy_mode_impls(&self) -> String {
        serde_json::to_string(&crate::privacy_mode::get_supported_privacy_mode_impl())
            .unwrap_or_default()
    }

    fn is_root(&self) -> bool {
        is_root()
    }

    fn is_release(&self) -> bool {
        #[cfg(not(debug_assertions))]
        return true;
        #[cfg(debug_assertions)]
        return false;
    }

    fn is_share_rdp(&self) -> bool {
        is_share_rdp()
    }

    fn set_share_rdp(&self, _enable: bool) {
        set_share_rdp(_enable);
    }

    fn is_installed_lower_version(&self) -> bool {
        is_installed_lower_version()
    }

    fn closing(&mut self, x: i32, y: i32, w: i32, h: i32) {
        crate::server::input_service::fix_key_down_timeout_at_exit();
        LocalConfig::set_size(x, y, w, h);
    }

    fn get_size(&mut self) -> Value {
        let s = LocalConfig::get_size();
        let mut v = Vec::new();
        v.push(s.0);
        v.push(s.1);
        v.push(s.2);
        v.push(s.3);
        Value::from_iter(v)
    }

    fn get_mouse_time(&self) -> f64 {
        get_mouse_time()
    }

    fn check_mouse_time(&self) {
        check_mouse_time()
    }

    fn get_connect_status(&mut self) -> Value {
        let mut v = Value::array(0);
        let x = get_connect_status();
        v.push(x.status_num);
        v.push(x.key_confirmed);
        v.push(x.id);
        v
    }

    #[inline]
    fn get_peer_value(id: String, p: PeerConfig) -> Value {
        let values = vec![
            id,
            p.info.username.clone(),
            p.info.hostname.clone(),
            p.info.platform.clone(),
            p.options.get("alias").unwrap_or(&"".to_owned()).to_owned(),
        ];
        Value::from_iter(values)
    }

    fn get_peer(&self, id: String) -> Value {
        let c = get_peer(id.clone());
        Self::get_peer_value(id, c)
    }

    fn get_fav(&self) -> Value {
        Value::from_iter(get_fav())
    }

    fn store_fav(&self, fav: Value) {
        let mut tmp = vec![];
        fav.values().for_each(|v| {
            if let Some(v) = v.as_string() {
                if !v.is_empty() {
                    tmp.push(v);
                }
            }
        });
        store_fav(tmp);
    }

    fn get_recent_sessions(&mut self) -> Value {
        // to-do: limit number of recent sessions, and remove old peer file
        let peers: Vec<Value> = PeerConfig::peers(None)
            .drain(..)
            .map(|p| Self::get_peer_value(p.0, p.2))
            .collect();
        Value::from_iter(peers)
    }

    fn get_icon(&mut self) -> String {
        get_icon()
    }

    fn remove_peer(&mut self, id: String) {
        PeerConfig::remove(&id);
    }

    fn remove_discovered(&mut self, id: String) {
        remove_discovered(id);
    }

    fn send_wol(&mut self, id: String) {
        crate::lan::send_wol(id)
    }

    fn new_remote(&mut self, id: String, remote_type: String, force_relay: bool) {
        new_remote(id, remote_type, force_relay)
    }

    fn is_process_trusted(&mut self, _prompt: bool) -> bool {
        is_process_trusted(_prompt)
    }

    fn is_can_screen_recording(&mut self, _prompt: bool) -> bool {
        is_can_screen_recording(_prompt)
    }

    fn is_installed_daemon(&mut self, _prompt: bool) -> bool {
        is_installed_daemon(_prompt)
    }

    fn get_error(&mut self) -> String {
        get_error()
    }

    fn is_login_wayland(&mut self) -> bool {
        is_login_wayland()
    }

    fn current_is_wayland(&mut self) -> bool {
        current_is_wayland()
    }

    fn get_software_update_url(&self) -> String {
        crate::SOFTWARE_UPDATE_URL.lock().unwrap().clone()
    }

    fn get_new_version(&self) -> String {
        get_new_version()
    }

    fn get_version(&self) -> String {
        get_version()
    }

    fn get_fingerprint(&self) -> String {
        get_fingerprint()
    }

    fn get_app_name(&self) -> String {
        get_app_name()
    }

    fn get_software_ext(&self) -> String {
        #[cfg(windows)]
        let p = "exe";
        #[cfg(target_os = "macos")]
        let p = "dmg";
        #[cfg(target_os = "linux")]
        let p = "deb";
        p.to_owned()
    }

    fn get_software_store_path(&self) -> String {
        let mut p = std::env::temp_dir();
        let name = crate::SOFTWARE_UPDATE_URL
            .lock()
            .unwrap()
            .split("/")
            .last()
            .map(|x| x.to_owned())
            .unwrap_or(crate::get_app_name());
        p.push(name);
        format!("{}.{}", p.to_string_lossy(), self.get_software_ext())
    }

    fn create_shortcut(&self, _id: String) {
        #[cfg(windows)]
        create_shortcut(_id)
    }

    fn discover(&self) {
        std::thread::spawn(move || {
            allow_err!(crate::lan::discover());
        });
    }

    fn get_lan_peers(&self) -> String {
        // let peers = get_lan_peers()
        //     .into_iter()
        //     .map(|mut peer| {
        //         (
        //             peer.remove("id").unwrap_or_default(),
        //             peer.remove("username").unwrap_or_default(),
        //             peer.remove("hostname").unwrap_or_default(),
        //             peer.remove("platform").unwrap_or_default(),
        //         )
        //     })
        //     .collect::<Vec<(String, String, String, String)>>();
        serde_json::to_string(&get_lan_peers()).unwrap_or_default()
    }

    fn get_uuid(&self) -> String {
        get_uuid()
    }

    fn open_url(&self, url: String) {
        #[cfg(windows)]
        let p = "explorer";
        #[cfg(target_os = "macos")]
        let p = "open";
        #[cfg(target_os = "linux")]
        let p = if std::path::Path::new("/usr/bin/firefox").exists() {
            "firefox"
        } else {
            "xdg-open"
        };
        allow_err!(std::process::Command::new(p).arg(url).spawn());
    }

    fn change_id(&self, id: String) {
        reset_async_job_status();
        let old_id = self.get_id();
        change_id_shared(id, old_id);
    }

    fn http_request(&self, url: String, method: String, body: Option<String>, header: String) {
        http_request(url, method, body, header)
    }

    fn post_request(&self, url: String, body: String, header: String) {
        post_request(url, body, header)
    }

    fn is_ok_change_id(&self) -> bool {
        hbb_common::machine_uid::get().is_ok()
    }

    fn get_async_job_status(&self) -> String {
        get_async_job_status()
    }

    fn get_http_status(&self, url: String) -> Option<String> {
        get_async_http_status(url)
    }

    fn t(&self, name: String) -> String {
        crate::client::translate(name)
    }

    fn is_xfce(&self) -> bool {
        crate::platform::is_xfce()
    }

    fn get_api_server(&self) -> String {
        get_api_server()
    }

    fn has_hwcodec(&self) -> bool {
        has_hwcodec()
    }

    fn has_vram(&self) -> bool {
        has_vram()
    }

    fn get_langs(&self) -> String {
        get_langs()
    }

    fn video_save_directory(&self, root: bool) -> String {
        video_save_directory(root)
    }

    fn handle_relay_id(&self, id: String) -> String {
        handle_relay_id(&id).to_owned()
    }

    fn get_login_device_info(&self) -> String {
        get_login_device_info_json()
    }

    fn support_remove_wallpaper(&self) -> bool {
        support_remove_wallpaper()
    }

    fn has_valid_2fa(&self) -> bool {
        has_valid_2fa()
    }

    fn generate2fa(&self) -> String {
        generate2fa()
    }

    pub fn verify2fa(&self, code: String) -> bool {
        verify2fa(code)
    }

    fn verify_login(&self, raw: String, id: String) -> bool {
        crate::verify_login(&raw, &id)
    }

    fn generate_2fa_img_src(&self, data: String) -> String {
        let v = qrcode_generator::to_png_to_vec(data, qrcode_generator::QrCodeEcc::Low, 128)
            .unwrap_or_default();
        let s = hbb_common::sodiumoxide::base64::encode(
            v,
            hbb_common::sodiumoxide::base64::Variant::Original,
        );
        format!("data:image/png;base64,{s}")
    }

    pub fn check_hwcodec(&self) {
        check_hwcodec()
    }

    fn is_option_fixed(&self, key: String) -> bool {
        crate::ui_interface::is_option_fixed(&key)
    }

    fn get_builtin_option(&self, key: String) -> String {
        crate::ui_interface::get_builtin_option(&key)
    }

    fn is_remote_modify_enabled_by_control_permissions(&self) -> String {
        match crate::ui_interface::is_remote_modify_enabled_by_control_permissions() {
            Some(true) => "true",
            Some(false) => "false",
            None => "",
        }
        .to_string()
    }
}

impl sciter::EventHandler for UI {
    sciter::dispatch_script_call! {
        fn t(String);
        fn get_api_server();
        fn is_xfce();
        fn using_public_server();
        fn is_custom_client();
        fn is_outgoing_only();
        fn is_incoming_only();
        fn is_disable_settings();
        fn is_disable_account();
        fn is_disable_installation();
        fn is_disable_ab();
        fn get_id();
        fn temporary_password();
        fn update_temporary_password();
        fn set_permanent_password(String);
        fn is_local_permanent_password_set();
        fn is_permanent_password_set();
        fn get_remote_id();
        fn set_remote_id(String);
        fn closing(i32, i32, i32, i32);
        fn get_size();
        fn new_remote(String, String, bool);
        fn send_wol(String);
        fn remove_peer(String);
        fn remove_discovered(String);
        fn get_connect_status();
        fn get_mouse_time();
        fn check_mouse_time();
        fn get_recent_sessions();
        fn get_peer(String);
        fn get_fav();
        fn store_fav(Value);
        fn recent_sessions_updated();
        fn get_icon();
        fn install_me(String, String);
        fn is_installed();
        fn get_supported_privacy_mode_impls();
        fn is_root();
        fn is_release();
        fn set_socks(String, String, String);
        fn get_socks();
        fn is_share_rdp();
        fn set_share_rdp(bool);
        fn is_installed_lower_version();
        fn install_path();
        fn install_options();
        fn goto_install();
        fn is_process_trusted(bool);
        fn is_can_screen_recording(bool);
        fn is_installed_daemon(bool);
        fn get_error();
        fn is_login_wayland();
        fn current_is_wayland();
        fn get_options();
        fn get_option(String);
        fn get_local_option(String);
        fn set_local_option(String, String);
        fn get_peer_option(String, String);
        fn peer_has_password(String);
        fn forget_password(String);
        fn set_peer_option(String, String, String);
        fn get_license();
        fn test_if_valid_server(String, bool);
        fn get_sound_inputs();
        fn set_options(Value);
        fn set_option(String, String);
        fn get_software_update_url();
        fn get_new_version();
        fn get_version();
        fn get_fingerprint();
        fn update_me(String);
        fn show_run_without_install();
        fn run_without_install();
        fn get_app_name();
        fn get_software_store_path();
        fn get_software_ext();
        fn open_url(String);
        fn change_id(String);
        fn get_async_job_status();
        fn post_request(String, String, String);
        fn is_ok_change_id();
        fn create_shortcut(String);
        fn discover();
        fn get_lan_peers();
        fn get_uuid();
        fn has_hwcodec();
        fn has_vram();
        fn get_langs();
        fn video_save_directory(bool);
        fn handle_relay_id(String);
        fn get_login_device_info();
        fn support_remove_wallpaper();
        fn has_valid_2fa();
        fn generate2fa();
        fn generate_2fa_img_src(String);
        fn verify2fa(String);
        fn check_hwcodec();
        fn verify_login(String, String);
        fn is_option_fixed(String);
        fn get_builtin_option(String);
        fn is_remote_modify_enabled_by_control_permissions();
    }
}

impl sciter::host::HostHandler for UIHostHandler {
    fn on_graphics_critical_failure(&mut self) {
        log::error!("Critical rendering error: e.g. DirectX gfx driver error. Most probably bad gfx drivers.");
    }
}

#[cfg(not(target_os = "linux"))]
fn get_sound_inputs() -> Vec<String> {
    let mut out = Vec::new();
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    if let Ok(devices) = host.devices() {
        for device in devices {
            if device.default_input_config().is_err() {
                continue;
            }
            if let Ok(name) = device.name() {
                out.push(name);
            }
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn get_sound_inputs() -> Vec<String> {
    crate::platform::linux::get_pa_sources()
        .drain(..)
        .map(|x| x.1)
        .collect()
}

// sacrifice some memory
pub fn value_crash_workaround(values: &[Value]) -> Arc<Vec<Value>> {
    let persist = Arc::new(values.to_vec());
    STUPID_VALUES.lock().unwrap().push(persist.clone());
    persist
}

pub fn get_icon() -> String {
    // 128x128
    #[cfg(target_os = "macos")]
    // 128x128 on 160x160 canvas, then shrink to 128, mac looks better with padding
    {
        "data:image/png;base64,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".into()
    }
    #[cfg(not(target_os = "macos"))] // 128x128 no padding
    {
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAACNAAAAjQCAYAAAD/iEBWAAAAAXNSR0IArs4c6QAAAARnQU1BAACxjwv8YQUAAAAJcEhZcwAADsQAAA7EAZUrDhsAAOabSURBVHhe7Nxblt1IEiVWdQ9HQ9IANSRNp1VoFpuRzHjgXjgcZnb2Xour8isr/GWOcDvM//G//uP/AgAAAAAAAACAUP/zv/8LAAAAAAAAAACRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAAgGgCNAAAAAAAAAAARBOgAQAAAAAAAAAgmgANAAAAAAAAAADRBGgAAAAAAAAAAIgmQAMAAAAAAAAAQDQBGgAAAAAAAAAAognQAAAAAAAAAAAQTYAGAAAAAAAAAIBoAjQAAAAAAAAAAEQToAEAAAAAAAAAIJoADQAAAAAAAAAA0QRoAAAAAAAAAACIJkADAAAAAAAAAEA0ARoAAAAAAAAAAKIJ0AAAAAAAAAAAEE2ABgAAAAAAAACAaAI0AAAAAAAAAABEE6ABAAAAAAAAACCaAA0AAAAAAAAAANEEaAAAAAAAAAAAiCZAAwAAAAAAAABANAEaAAAAAAAAAACiCdAAAAAAAAAAABBNgAYAAAAAAAAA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WtJAAwAAAAAAAABAaxpoAAAAAAAAAABoTQMNAAAAAAAAAACtaaABAAAAAAAAAKA1DTQAAAAAAAAAALSmgQYAAAAAAAAAgNY00AAAAAAAAAAA0JoGGgAAAAAAAAAAWtNAAwAAAAAAAABAaxpoAAAAAAAAAABoTQMNAAAAAAAAAACtaaABAAAAAAAAAKA1DTQAAAAAAAAAALSmgQYAAAAAAAAAgNY00AAAAAAAAAAA0JoGGgAAAAAAAAAAWtNAAwAAAAAAAABAaxpoAAAAAAAAAABoTQMNAAAAAAAAAACtaaABAAAAAAAAAKA1DTQAAAAAAAAAALSmgQYAAAAAAAAAgNY00AAAAAAAAAAA0JoGGgAAAAAAAAAAWtNAAwAAAAAAAABAaxpoAAAAAAAAAABoTQMNAAAAAAAAAACtaaABAAAAAAAAAKA1DTQAAAAAAAAAALSmgQYAAAAAAAAAgNY00AAAAAAAAAAA0JoGGgAAAAAAAAAAWtNAAwAAAAAAAABAaxpoAAAAAAAAAABoTQMNAAAAAAAAAACtaaABAAAAAAAAAKA1DTQAAAAAAAAAALSmgQYAAAAAAAAAgNY00AAAAAAAAAAA0JoGGgAAAAAAAAAAWtNAAwAAAAAAAABAaxpoAAAAAAAAAABoTQMNAAAAAAAAAACtaaABAAAAAAAAAKA1DTQAwP9v1w4EAAAAGAbdn/ogK44AAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBNoAEAAAAAAAAAIE2gAQAAAAAAAAAgTaABAAAAAAAAACBsO4IbieDq6cdqAAAAAElFTkSuQmCC".into()
    }
}
