use crate::input::Input;
use gpui::{App, AppContext, Context, Entity};
use netclip_core::config::Config;
use toml_edit::{DocumentMut, Item, Value};

fn display_value(value: &Value) -> String {
    let mut clean = value.clone();
    clean.decor_mut().clear();
    clean.as_str().map(str::to_owned).unwrap_or_else(|| clean.to_string().trim().to_owned())
}

pub struct Field {
    pub path: Vec<String>,
    pub input: Entity<Input>,
    initial: String,
    string: bool,
    pub boolean: bool,
    pub focus: gpui::FocusHandle,
    pub multiline: Option<Entity<crate::multiline::Multiline>>,
}

pub fn page(path: &[String]) -> usize {
    match path.first().map(String::as_str) {
        Some("device" | "network") => 1,
        Some("layout") => 2,
        Some("input") => 3,
        Some("clipboard") => 4,
        Some("ui" | "logging" | "debug") => 5,
        Some("security") => 6,
        _ => 7,
    }
}

fn lookup<'a>(doc: &'a DocumentMut, path: &[String]) -> Option<&'a Item> {
    let mut item = doc.as_item();
    for key in path { item = item.get(key.as_str())?; }
    Some(item)
}

pub fn fields(text: &str, cx: &mut Context<crate::Settings>) -> Result<Vec<Field>, String> {
    let doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let defaults = toml::to_string(&Config::default()).map_err(|e| e.to_string())?
        .parse::<DocumentMut>().map_err(|e| e.to_string())?;
    fn visit(item: &Item, path: &mut Vec<String>, doc: &DocumentMut, out: &mut Vec<(Vec<String>, String, bool, bool)>) {
        if let Some(table) = item.as_table() {
            for (key, child) in table.iter() {
                path.push(key.to_owned());
                visit(child, path, doc, out);
                path.pop();
            }
        } else if let Some(value) = lookup(doc, path).unwrap_or(item).as_value() {
            let string = value.as_str().is_some();
            let display = display_value(value);
            out.push((path.clone(), display, string, value.as_bool().is_some()));
        }
    }
    let mut raw = Vec::new();
    visit(defaults.as_item(), &mut Vec::new(), &doc, &mut raw);
    Ok(raw.into_iter().map(|(path, initial, string, boolean)| {
        let secret = path == ["security", "psk"];
        let input = cx.new(|cx| {
            let mut input = Input::with_value(initial.clone(), cx);
            input.set_secret(secret);
            input
        });
        let multiline = if path == ["clipboard", "formats", "exclude"] {
            let rules = format!("v = {initial}").parse::<DocumentMut>().ok()
                .and_then(|d| d["v"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("
")))
                .unwrap_or_default();
            Some(cx.new(|cx| crate::multiline::Multiline::with_value(rules, cx)))
        } else { None };
        Field { path, input, initial, string, boolean, multiline, focus: cx.focus_handle().tab_stop(boolean) }
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_are_strings_and_keep_array_comments() {
        let doc = "exclude = [\n  '^旧$' # 保留注释\n]\n".parse::<DocumentMut>().unwrap();
        let rules = [r#"^中文\d+"quoted"$"#, r#"a\b"#];
        let array = update_rules(doc["exclude"].as_array(), &rules);
        let text = format!("exclude = {array}");
        assert!(text.contains("保留注释"));
        let parsed = text.parse::<DocumentMut>().unwrap();
        let actual: Vec<_> = parsed["exclude"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(actual, rules);
    }
    #[test]
    fn boolean_display_ignores_toml_decoration() {
        let doc = "tray = true # comment\nnotify = false\n".parse::<DocumentMut>().unwrap();
        assert_eq!(display_value(doc["tray"].as_value().unwrap()), "true");
        assert_eq!(display_value(doc["notify"].as_value().unwrap()), "false");
        let defaults = toml::to_string(&Config::default()).unwrap().parse::<DocumentMut>().unwrap();
        assert_eq!(display_value(defaults["ui"]["tray"].as_value().unwrap()), "true");
        assert_eq!(display_value(defaults["ui"]["notify"].as_value().unwrap()), "true");
    }
}

pub fn resolve_log_field(fields: &mut [Field], base: &std::path::Path, cx: &mut Context<crate::Settings>) {
    if let Some(field) = fields.iter_mut().find(|f| f.path == ["logging", "file"]) {
        let path = netclip_core::config::resolve_log_path(base, field.input.read(cx).value());
        let absolute = path.to_string_lossy().into_owned();
        field.input.update(cx, |v, cx| v.set_value(absolute.clone(), cx));
        field.initial = absolute;
    }
}

fn update_rules(old: Option<&toml_edit::Array>, rules: &[&str]) -> toml_edit::Array {
    let mut array = old.cloned().unwrap_or_default();
    for (i, rule) in rules.iter().enumerate() {
        if let Some(previous) = array.get_mut(i) {
            if previous.as_str() != Some(*rule) {
                let mut next = Value::from(*rule);
                *next.decor_mut() = previous.decor().clone();
                *previous = next;
            }
        } else { array.push(*rule); }
    }
    while array.len() > rules.len() { array.remove(array.len()-1); }
    array
}

pub fn document(original: &str, fields: &[Field], cx: &App) -> Result<String, String> {
    let mut doc = original.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    for field in fields {
        let text = field.input.read(cx).value();
        let mut value = if let Some(multiline) = &field.multiline {
            let rules = multiline.read(cx).value().lines().filter(|s| !s.is_empty()).collect::<Vec<_>>();
            let initial = format!("v = {}", field.initial).parse::<DocumentMut>().ok();
            let initial_rules = initial.as_ref().and_then(|d| d["v"].as_array())
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default();
            if rules == initial_rules { continue; }
            let old = lookup(&doc, &field.path).and_then(Item::as_array);
            Value::Array(update_rules(old, &rules))
        } else if text == field.initial { continue; } else if field.string { Value::from(text) } else {
            let parsed = format!("v = {text}").parse::<DocumentMut>().map_err(|e| format!("{}：{e}", field.path.join(".")))?;
            parsed["v"].as_value().cloned().ok_or_else(|| "需要 TOML 值".to_owned())?
        };
        let mut item = doc.as_item_mut();
        for key in &field.path[..field.path.len()-1] {
            if item.get(key.as_str()).is_none() { item[key.as_str()] = Item::Table(toml_edit::Table::new()); }
            item = item.get_mut(key.as_str()).ok_or_else(|| key.clone())?;
            if !item.is_table() { return Err(format!("{key} 不是表")); }
        }
        let key = field.path.last().unwrap();
        if let Some(old) = item.get(key.as_str()).and_then(Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        }
        item[key.as_str()] = Item::Value(value);
    }
    Ok(doc.to_string())
}

pub fn label(path: &[String]) -> String {
    let key = path.last().map(String::as_str).unwrap_or("");
    let text = match key {
        "name" => "设备名称", "listen_host" => "监听地址", "listen_port" => "输入端口",
        "clip_port" => "剪贴板端口", "file_port" => "文件端口", "peer_ip" => "对端地址",
        "peer_port" => "对端端口", "nodelay" => "低延迟发送",
        "peer_position" => "对端位置", "peer_screen" => "对端屏幕", "local_screen" => "本机屏幕",
        "edge_band_px" => "边缘宽度（像素）", "arm_delay_ms" => "触发延时（毫秒）",
        "share_mouse" => "共享鼠标", "share_keyboard" => "共享键盘",
        "forward_media_keys" => "转发媒体键", "hotkey_recapture" => "收回快捷键",
        "hotkey_toggle" => "切换快捷键", "enable" => "启用剪贴板同步",
        "sync_text" => "同步文本", "sync_rtf" => "同步富文本", "sync_html" => "同步 HTML",
        "sync_image" => "同步图片", "sync_files" => "同步文件", "receive_dir" => "接收目录",
        "auto_transfer_max_mb" => "自动传输阈值（MB）", "over_threshold_action" => "超出阈值处理",
        "psk" => "共享密钥", "tray" => "显示托盘", "notify" => "显示通知",
        "level" => "日志级别", "file" => "日志文件",
        "alignment" => "屏幕对齐", "warp_inset_px" => "光标内移距离（像素）",
        "switch_cooldown_ms" => "切换冷却（毫秒）", "shared_band" => "共享边范围",
        "lock_mouse_on_drag" => "拖拽时锁定鼠标", "backend" => "输入后端",
        "local_hotkeys" => "本机保留快捷键", "debug_keys" => "按键诊断条数",
        "input_queue_max" => "输入队列容量", "move_coalesce_ms" => "移动合并间隔（毫秒）",
        "heartbeat_sec" => "心跳间隔（秒）", "timeout_sec" => "连接超时（秒）",
        "reconnect_interval_sec" => "重连间隔（秒）", "connect_timeout_sec" => "拨号超时（秒）",
        "tcp_keepalive" => "保持 TCP 连接", "recapture_on_disconnect" => "断线收回控制",
        "debounce_ms" => "剪贴板防抖（毫秒）", "max_payload_mb" => "单次同步上限（MB）",
        "open_retry_ms" => "剪贴板重试间隔（毫秒）", "per_format_max_mb" => "单格式上限（MB）",
        "forward_all" => "转发私有格式", "exclude" => "排除格式正则",
        "exclude_by_process" => "按进程排除格式", "allow_private" => "私有格式白名单",
        "paste_priority" => "粘贴格式优先级", "compress" => "压缩剪贴板数据",
        "inline_html_refs" => "嵌入 HTML 图片", "ole_finish" => "完成 OLE 剪贴板处理",
        "deliver" => "文件交付方式", "staging_ttl_min" => "暂存保留时间（分钟）",
        "chunk_size_kb" => "文件分块大小（KB）", "verify_sha256" => "校验文件完整性",
        "max_mb" => "日志大小上限（MB）", "backups" => "日志备份数量",
        "mouse" => "鼠标诊断", "mouse_sample_every" => "鼠标采样间隔",
        "mouse_file" => "鼠标诊断文件", "client_sample_ms" => "客户端采样间隔（毫秒）",
        "chain_lines" => "链路诊断条数", _ => "高级参数",
    };
    text.to_owned()
}

pub fn options(path: &[String]) -> &'static [(&'static str, &'static str)] {
    match path.last().map(String::as_str) {
        Some("alignment") => &[("start", "起点"), ("center", "居中"), ("end", "终点")],
        Some("over_threshold_action") => &[("ask", "询问"), ("skip", "跳过"), ("transfer", "传输")],
        Some("deliver") => &[("folder", "保存到目录"), ("clipboard", "放入剪贴板")],
        Some("backend") => &[("auto", "自动"), ("native", "原生")],
        Some("level") => &[("DEBUG", "调试"), ("INFO", "信息"), ("WARN", "警告"), ("ERROR", "错误")],
        _ => &[],
    }
}

pub fn hint(path: &[String]) -> &'static str {
    match path.last().map(String::as_str) {
        Some("peer_screen" | "local_screen") => "格式为 [横坐标, 纵坐标, 宽度, 高度]，单位为像素。",
        Some("shared_band") => "格式为 [起点比例, 终点比例]，范围 0 至 1，跨度至少 0.2。",
        Some("listen_host" | "peer_ip") => "输入 IP 地址或主机名。",
        Some("listen_port" | "clip_port" | "file_port" | "peer_port") => "端口范围为 1 至 65535。",
        Some("psk") => "两台设备必须使用相同的共享密钥。",
        Some("exclude") => "每行一条正则表达式，空行会忽略。",
        Some("allow_private" | "paste_priority" | "local_hotkeys" | "open_retry_ms" | "exclude_by_process") => "使用 TOML 数组格式，复杂内容可在高级配置中编辑。",
        Some("receive_dir") => "留空使用默认接收目录。",
        _ => "",
    }
}
