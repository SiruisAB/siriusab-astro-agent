use std::env;
use std::path::PathBuf;
#[cfg(not(windows))]
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

pub(crate) const MODES: [(&str, &str); 4] = [
    ("agent", "Agent"),
    ("chat", "Chat"),
    ("research", "Research"),
    ("code", "Code"),
];

#[cfg(windows)]
pub(crate) fn local_timestamp() -> String {
    #[repr(C)]
    #[derive(Default)]
    struct LocalTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millisecond: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut LocalTime);
    }
    let mut time = LocalTime::default();
    // GetLocalTime writes a SYSTEMTIME value into this correctly sized structure.
    unsafe { GetLocalTime(&mut time) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

#[cfg(not(windows))]
pub(crate) fn local_timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

pub(crate) fn nonnegative_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

pub(crate) fn provider_name(profile: &Value) -> &str {
    profile["provider"]
        .as_str()
        .or(profile["label"].as_str())
        .or(profile["id"].as_str())
        .unwrap_or("默认供应商")
}

pub(crate) fn model_name(profile: &Value) -> &str {
    [&profile["model"], &profile["label"], &profile["id"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|name| !name.trim().is_empty())
        .unwrap_or("选择模型")
}

pub(crate) fn matches_session_filter(item: &Value, archived: bool, lowercase_query: &str) -> bool {
    item["archived"].as_bool().unwrap_or(false) == archived
        && (lowercase_query.is_empty()
            || item["title"]
                .as_str()
                .unwrap_or("新对话")
                .to_lowercase()
                .contains(lowercase_query))
}

pub(crate) fn local_timestamp_seconds(value: &str) -> Option<i64> {
    let (date, time) = value.split_once('T')?;
    let mut date_parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let year = date_parts.next()??;
    let month = date_parts.next()??;
    let day = date_parts.next()??;
    let mut time_parts = time
        .split(':')
        .map(|part| part.get(..2).unwrap_or(part).parse::<i64>().ok());
    let hour = time_parts.next()??;
    let minute = time_parts.next()??;
    let second = time_parts.next()??;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.rem_euclid(4) == 0
            && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0) =>
        {
            29
        }
        2 => 28,
        _ => 0,
    };
    if year < 1
        || !(1..=12).contains(&month)
        || !(1..=days_in_month).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    // Convert a local calendar date to a timezone-independent linear value;
    // session timestamps are stored as local, timezone-naive ISO strings.
    let adjusted_year = year - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

pub(crate) fn session_recency_label(updated: &str, now: &str) -> Option<String> {
    let age = local_timestamp_seconds(now)?
        .saturating_sub(local_timestamp_seconds(updated)?)
        .max(0);
    Some(if age < 60 {
        "刚刚".into()
    } else if age < 3_600 {
        format!("{}分", age / 60)
    } else if age < 86_400 {
        format!("{}时", age / 3_600)
    } else if age < 30 * 86_400 {
        format!("{}天", age / 86_400)
    } else if age < 365 * 86_400 {
        format!("{}月", age / (30 * 86_400))
    } else {
        format!("{}年", age / (365 * 86_400))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UiPreferences {
    pub(crate) scale: f32,
    pub(crate) default_mode: String,
    pub(crate) onboarding_done: bool,
    pub(crate) mode_prompt_disabled: Vec<String>,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            scale: 0.95,
            default_mode: "agent".to_owned(),
            onboarding_done: false,
            mode_prompt_disabled: Vec::new(),
        }
    }
}

pub(crate) fn normalize_mode(mode: &str) -> &'static str {
    match mode {
        "chat" => "chat",
        "research" => "research",
        "code" => "code",
        _ => "agent",
    }
}

pub(crate) fn ui_preferences_path() -> Option<PathBuf> {
    env::var_os("APPDATA")
        .or_else(|| env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .map(|base| base.join("AstroAgent").join("native-ui.json"))
}

pub(crate) fn parse_ui_preferences(contents: &str) -> UiPreferences {
    let Ok(value) = serde_json::from_str::<Value>(contents) else {
        return UiPreferences::default();
    };
    UiPreferences {
        scale: value["scale"]
            .as_f64()
            .map(nearest_ui_scale)
            .unwrap_or(0.95),
        default_mode: value["default_mode"]
            .as_str()
            .map(normalize_mode)
            .unwrap_or("agent")
            .to_owned(),
        onboarding_done: value["onboarding_done"].as_bool().unwrap_or(false),
        mode_prompt_disabled: value["mode_prompt_disabled"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| normalize_mode(s).to_owned()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

pub(crate) fn load_ui_preferences() -> UiPreferences {
    let Some(path) = ui_preferences_path() else {
        return UiPreferences::default();
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return UiPreferences::default();
    };
    parse_ui_preferences(&contents)
}

pub(crate) fn nearest_ui_scale(scale: f64) -> f32 {
    [0.85_f32, 0.90, 0.95, 1.0, 1.05, 1.10, 1.15, 1.20]
        .into_iter()
        .min_by(|left, right| {
            ((*left as f64 - scale).abs()).total_cmp(&((*right as f64 - scale).abs()))
        })
        .unwrap_or(0.95)
}

pub(crate) fn save_ui_preferences(prefs: &UiPreferences) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let path = ui_preferences_path().ok_or("找不到当前用户的配置目录")?;
    let parent = path.parent().ok_or("界面设置路径无效")?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    std::fs::write(
        path,
        serde_json::to_vec(&json!({
            "scale": nearest_ui_scale(prefs.scale as f64),
            "default_mode": normalize_mode(&prefs.default_mode),
            "onboarding_done": prefs.onboarding_done,
            "mode_prompt_disabled": prefs.mode_prompt_disabled,
        }))
        .map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn find_project_root() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(current) = env::current_dir() {
        candidates.push(current);
    }
    if let Ok(executable) = env::current_exe()
        && let Some(parent) = executable.parent()
    {
        candidates.push(parent.to_path_buf());
    }

    for candidate in candidates {
        for ancestor in candidate.ancestors() {
            if ancestor.join("workspace.py").is_file()
                && ancestor.join("contracts/api_schema.json").is_file()
            {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

pub(crate) fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

pub(crate) fn single_decision_value(interaction: &Value, decision: Value) -> Value {
    if interaction["protocol"] == "per_call" {
        decision
    } else {
        json!({"decisions": [decision]})
    }
}

pub(crate) fn make_approval_decision(
    choice: &str,
    action: &Value,
    edited_args: Option<&String>,
    note: Option<&String>,
) -> Result<Value, String> {
    let allowed = action["allowed_decisions"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![json!("approve"), json!("edit"), json!("reject")]);
    if !allowed.iter().any(|value| value.as_str() == Some(choice)) {
        return Err("该操作不支持所选的审批决策。".to_owned());
    }

    let mut decision = json!({"type": choice});
    match choice {
        "edit" => {
            let args_text = edited_args.ok_or_else(|| "缺少修改后的参数".to_owned())?;
            let args: Value = serde_json::from_str(args_text)
                .map_err(|error| format!("修改后的参数 JSON 无效：{error}"))?;
            if !args.is_object() {
                return Err("修改后的参数必须是 JSON 对象。".to_owned());
            }
            decision["edited_action"] = json!({"name": action["name"], "args": args});
        }
        "reject" => {
            let reason = note
                .map(String::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or("用户拒绝执行；不要重复提交此操作。");
            decision["message"] = json!(reason);
        }
        "respond" => {
            let message = note.map(String::as_str).unwrap_or_default().trim();
            if message.is_empty() {
                return Err("请填写回复内容。".to_owned());
            }
            decision["message"] = json!(message);
        }
        _ => {}
    }
    Ok(decision)
}
