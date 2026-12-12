//! The rows of the settings screen: the same six categories as the app, each row one setting of the
//! shared schema (or one terminal-only `ui.*` setting), with what kind of value it takes.

use serde_json::{Value, json};

pub const CATEGORIES: [(&str, &str); 6] = [
    ("Models", "どのモデルを、どう使うか"),
    ("Chat & Coding", "返信と道具の使い方・承認"),
    ("Appearance", "見た目と表示"),
    ("Data & Privacy", "履歴・保存先・検索"),
    ("Sharing", "鍵を渡さずにモデルを貸す・借りる"),
    ("Advanced & About", "時間切れ・上限・場所・版"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoKind {
    Version,
    UserFile,
    ProjectFile,
    Trust,
    DataDir,
    SecretsFile,
    ShareConnection,
    SharePending,
    ShareGrants,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Choice(&'static [&'static str]),
    Whole(u64, u64),
    Decimal(f64, f64),
    OptWhole,
    OptDecimal(f64, f64),
    Text,
    /// opens the model picker
    OpenModel,
    OpenProviders,
    OpenPermissions,
    /// shows a computed line; cannot be edited
    Info(InfoKind),
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub category: usize,
    /// the dotted key (empty for rows that open a screen or show information)
    pub key: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    /// takes effect the next time the program starts
    pub restart: bool,
}

const fn row(category: usize, key: &'static str, label: &'static str, kind: Kind) -> Row {
    Row { category, key, label, kind, restart: false }
}

const fn restart(mut r: Row) -> Row {
    r.restart = true;
    r
}

const MODES: &[&str] = &["ask", "auto-edit", "plan", "yolo"];
const AGENTS: &[&str] = &["auto", "general", "coding", "research", "artifact", "file-analysis"];
const HTTP: &[&str] = &["always", "with_secrets", "never"];
const THEMES: &[&str] = &["auto", "dark", "light", "none"];
const THINK: &[&str] = &["full", "summary", "hidden"];

pub const ROWS: &[Row] = &[
    // Models
    row(0, "model", "モデル", Kind::OpenModel),
    row(0, "", "プロバイダ（接続先・キー）", Kind::OpenProviders),
    row(0, "thinking", "思考する", Kind::Bool),
    row(0, "effort", "速度⇔精度", Kind::Decimal(0.0, 1.0)),
    row(0, "online.temperature", "temperature", Kind::OptDecimal(0.0, 2.0)),
    row(0, "online.top_p", "top_p", Kind::OptDecimal(0.0, 1.0)),
    row(0, "online.max_tokens", "返信の最大トークン", Kind::OptWhole),
    row(0, "online.use_model_max", "モデルの最大出力を使う", Kind::Bool),
    row(0, "limits.default_max_tokens", "返信の長さの既定", Kind::Whole(1, 1_000_000)),
    row(0, "limits.connect_timeout_secs", "接続の待ち時間（秒）", Kind::Whole(1, 3600)),
    row(0, "limits.idle_timeout_secs", "無応答の待ち時間（秒）", Kind::Whole(1, 86_400)),
    row(0, "limits.retry_limit", "書き直しの回数", Kind::Whole(0, 20)),
    row(0, "fallback_enabled", "失敗したら別のモデルへ", Kind::Bool),
    row(0, "coding.enabled", "コーディングモード（分担）", Kind::Bool),
    row(0, "coding.max_tasks", "分担の最大数", Kind::Whole(1, 64)),
    row(0, "coding.parallel", "同時に動かす数", Kind::Whole(1, 64)),
    // Chat & Coding
    row(1, "mode", "承認のモード", Kind::Choice(MODES)),
    row(1, "", "承認のモードと規則を見る", Kind::OpenPermissions),
    row(1, "agent", "エージェント", Kind::Choice(AGENTS)),
    row(1, "tone", "口調", Kind::Text),
    row(1, "extra_prompt", "追加の指示", Kind::Text),
    row(1, "limits.max_tool_rounds", "道具を呼ぶ回数の上限", Kind::Whole(1, 1000)),
    row(1, "limits.repeat_limit", "同じ呼び出しで止める回数", Kind::Whole(2, 100)),
    row(1, "limits.command_timeout_secs", "コマンドの待ち時間（秒）", Kind::Whole(1, 86_400)),
    row(1, "limits.command_max_output_chars", "コマンド出力の最大文字数", Kind::Whole(100, 10_000_000)),
    row(1, "permissions.http_confirm", "HTTP の確認", Kind::Choice(HTTP)),
    row(1, "permissions.confirm_after_external", "外部の内容を読んだあとは確認", Kind::Bool),
    row(1, "compaction.enabled", "会話を自動で要約", Kind::Bool),
    row(1, "compaction.at_percent", "要約を始める文脈の割合（%）", Kind::Whole(30, 95)),
    row(1, "token_precheck.enabled", "送る前にトークンを確かめる", Kind::Bool),
    // Appearance
    restart(row(2, "ui.theme", "色（auto / dark / light / none）", Kind::Choice(THEMES))),
    restart(row(2, "ui.tui", "全画面表示", Kind::Bool)),
    row(2, "ui.mouse", "マウス（ホイールでスクロール）", Kind::Bool),
    row(2, "ui.markdown", "Markdown で表示", Kind::Bool),
    row(2, "ui.show_thinking", "思考の表示", Kind::Choice(THINK)),
    row(2, "ui.run_summary", "返信ごとの集計の行", Kind::Bool),
    row(2, "ui.code_fold_lines", "コードを畳む行数（0: 畳まない）", Kind::Whole(0, 10_000)),
    row(2, "ui.token_line", "送る前のトークン数の行", Kind::Bool),
    // Data & Privacy
    row(3, "title_max_chars", "セッション名の最大文字数", Kind::Whole(8, 200)),
    row(3, "limits.attach_max_chars", "添付の最大文字数", Kind::Whole(1000, 100_000_000)),
    row(3, "limits.read_max_chars", "ファイルを読む最大文字数", Kind::Whole(1000, 100_000_000)),
    row(3, "search.enabled", "Web 検索を使う", Kind::Bool),
    row(3, "search.searxng_url", "検索の送り先（SearXNG）", Kind::Text),
    row(3, "", "セッションの保存先", Kind::Info(InfoKind::DataDir)),
    row(3, "", "キーの保存先（値は表示しません）", Kind::Info(InfoKind::SecretsFile)),
    // Sharing
    row(4, "", "接続", Kind::Info(InfoKind::ShareConnection)),
    row(4, "", "承認待ち", Kind::Info(InfoKind::SharePending)),
    row(4, "", "共有中", Kind::Info(InfoKind::ShareGrants)),
    row(4, "share.relay_url", "リレーのアドレス（共有の窓口）", Kind::Text),
    row(4, "share.owner_name", "オーナーとしての表示名", Kind::Text),
    row(4, "share.guest_name", "ゲストとしての名前", Kind::Text),
    row(4, "share.serve_in_tui", "全画面の中で共有エージェントを動かす", Kind::Bool),
    row(4, "share.models", "共有に出すモデル（プロバイダ|モデル の一覧）", Kind::Text),
    row(4, "share.state_dir", "共有の状態の置き場所（空: データフォルダの share）", Kind::Text),
    row(4, "share.cap_budget_tokens", "上限: 1 件の予算（トークン）", Kind::Whole(1, 1_000_000_000_000)),
    row(4, "share.cap_requests_per_minute", "上限: 1 分あたりの回数", Kind::Whole(1, 100_000)),
    row(4, "share.cap_concurrency", "上限: 同時に動かす数", Kind::Whole(1, 1000)),
    row(4, "share.cap_ttl_secs", "上限: 許可の長さ（秒）", Kind::Whole(60, 31_536_000)),
    row(4, "share.cap_allow_tools", "道具（tools）の利用を許可できる", Kind::Bool),
    row(4, "share.assumed_max_tokens", "max_tokens がないリクエストの見積り", Kind::Whole(1, 10_000_000)),
    row(4, "share.request_stream_usage", "ストリームの使用量を提供元に求める", Kind::Bool),
    row(4, "share.reconnect_initial_ms", "再接続の最初の待ち（ミリ秒）", Kind::Whole(10, 3_600_000)),
    row(4, "share.reconnect_max_ms", "再接続の待ちの上限（ミリ秒）", Kind::Whole(10, 86_400_000)),
    row(4, "share.reconnect_jitter_percent", "再接続の待ちのばらつき（%）", Kind::Whole(0, 100)),
    row(4, "share.connect_timeout_secs", "接続の待ち時間（秒）", Kind::Whole(1, 600)),
    row(4, "share.socket_idle_secs", "ソケットが無音のとき切って繋ぎ直す（秒）", Kind::Whole(5, 86_400)),
    row(4, "share.http_timeout_secs", "リレー API の待ち時間（秒）", Kind::Whole(1, 600)),
    row(4, "share.upstream_connect_timeout_secs", "提供元への接続の待ち時間（秒）", Kind::Whole(1, 600)),
    row(4, "share.upstream_idle_timeout_secs", "提供元の無応答の待ち時間（秒）", Kind::Whole(1, 86_400)),
    row(4, "share.guest_poll_secs", "参加の返事を見に行く間隔（秒）", Kind::Whole(1, 3600)),
    row(4, "share.guest_poll_timeout_secs", "参加の返事を待つ時間（秒）", Kind::Whole(1, 604_800)),
    row(4, "share.spool_poll_ms", "コマンドの受け渡しを見る間隔（ミリ秒）", Kind::Whole(20, 60_000)),
    row(4, "share.state_save_secs", "エージェントの状態を保存する間隔（秒）", Kind::Whole(1, 3600)),
    row(4, "share.heartbeat_secs", "エージェントの生存の印の間隔（秒）", Kind::Whole(1, 600)),
    // Advanced & About
    row(5, "limits.hook_timeout_secs", "フックの待ち時間（秒）", Kind::Whole(1, 3600)),
    row(5, "limits.mcp_timeout_secs", "MCP の待ち時間（秒）", Kind::Whole(1, 3600)),
    row(5, "mcp.lazy_threshold", "MCP の道具を遅く渡す数", Kind::Whole(1, 10_000)),
    row(5, "limits.parallel_reads", "同時に読む数", Kind::Whole(1, 64)),
    row(5, "", "バージョン", Kind::Info(InfoKind::Version)),
    row(5, "", "設定ファイル（ユーザー）", Kind::Info(InfoKind::UserFile)),
    row(5, "", "設定ファイル（プロジェクト）", Kind::Info(InfoKind::ProjectFile)),
    row(5, "", "プロジェクトの信頼", Kind::Info(InfoKind::Trust)),
];

/// The rows of category [cat], as indices into [`ROWS`].
pub fn rows_of(cat: usize) -> Vec<usize> {
    ROWS.iter().enumerate().filter(|(_, r)| r.category == cat).map(|(i, _)| i).collect()
}

/// The value typed by the user, as the setting wants it. An empty text clears an optional setting.
pub fn parse(kind: Kind, text: &str) -> Result<Value, String> {
    let t = text.trim();
    match kind {
        Kind::Text => Ok(json!(text)),
        Kind::Whole(lo, hi) => {
            let n: u64 = t.parse().map_err(|_| "整数で書いてください".to_string())?;
            if n < lo || n > hi { Err(format!("{lo} 〜 {hi} で書いてください")) } else { Ok(json!(n)) }
        }
        Kind::Decimal(lo, hi) => {
            let n: f64 = t.parse().map_err(|_| "数で書いてください".to_string())?;
            if !(lo..=hi).contains(&n) { Err(format!("{lo} 〜 {hi} で書いてください")) } else { Ok(json!(n)) }
        }
        Kind::OptWhole => {
            if t.is_empty() {
                return Ok(Value::Null);
            }
            t.parse::<u64>().map(|n| json!(n)).map_err(|_| "整数で書いてください（空にすると既定）".to_string())
        }
        Kind::OptDecimal(lo, hi) => {
            if t.is_empty() {
                return Ok(Value::Null);
            }
            let n: f64 = t.parse().map_err(|_| "数で書いてください（空にすると既定）".to_string())?;
            if !(lo..=hi).contains(&n) { Err(format!("{lo} 〜 {hi} で書いてください")) } else { Ok(json!(n)) }
        }
        Kind::Bool | Kind::Choice(_) | Kind::OpenModel | Kind::OpenProviders | Kind::OpenPermissions | Kind::Info(_) => {
            Err("この行は文字では変えません".into())
        }
    }
}

/// A value as the row shows it.
pub fn show(v: &Value) -> String {
    match v {
        Value::Null => "（既定）".into(),
        Value::Bool(true) => "オン".into(),
        Value::Bool(false) => "オフ".into(),
        Value::String(s) if s.is_empty() => "（空）".into(),
        Value::String(s) => s.replace('\n', " "),
        Value::Array(a) if a.iter().all(Value::is_string) => {
            if a.is_empty() {
                "（なし）".into()
            } else {
                a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
            }
        }
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// The next choice after [current] (wrapping).
pub fn next_choice(options: &[&'static str], current: &str) -> &'static str {
    let i = options.iter().position(|o| *o == current).map_or(0, |i| i + 1);
    options[i % options.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{self, Settings};

    #[test]
    fn every_row_is_a_real_setting_with_a_value_of_the_right_shape() {
        let s = Settings::default();
        for r in ROWS.iter().filter(|r| !r.key.is_empty()) {
            if settings::is_cli_only(r.key) || settings::is_share_key(r.key) {
                continue;
            }
            let v = settings::get_value(&s, r.key).unwrap_or_else(|| panic!("{} is not a setting", r.key));
            match r.kind {
                Kind::Bool => assert!(v.is_boolean(), "{}", r.key),
                Kind::Choice(opts) => assert!(opts.contains(&v.as_str().unwrap_or("?")), "{}: {v}", r.key),
                Kind::Whole(lo, hi) => assert!(v.as_u64().is_some_and(|n| n >= lo && n <= hi), "{}: {v}", r.key),
                Kind::Decimal(lo, hi) => assert!(v.as_f64().is_some_and(|n| n >= lo && n <= hi), "{}: {v}", r.key),
                Kind::OptWhole | Kind::OptDecimal(..) => assert!(v.is_null() || v.is_number(), "{}", r.key),
                Kind::Text => assert!(v.is_string(), "{}", r.key),
                _ => {}
            }
        }
    }

    #[test]
    fn every_value_the_screen_can_write_is_accepted_by_the_schema() {
        let s = Settings::default();
        for r in ROWS.iter().filter(|r| !r.key.is_empty() && !settings::is_cli_only(r.key) && !settings::is_share_key(r.key)) {
            let sample = match r.kind {
                Kind::Bool => json!(true),
                Kind::Choice(opts) => json!(opts[0]),
                Kind::Whole(lo, _) => json!(lo),
                Kind::Decimal(lo, _) => json!(lo),
                Kind::OptWhole | Kind::OptDecimal(..) => Value::Null,
                Kind::Text => json!("x"),
                _ => continue,
            };
            settings::set_json(&s, r.key, sample.clone()).unwrap_or_else(|e| panic!("{} = {sample}: {e}", r.key));
        }
    }

    #[test]
    fn every_share_key_is_a_row_of_the_same_kind_with_a_default_that_fits() {
        use crate::settings::{SHARE_KEYS, ShareKind, ShareSettings};
        let d = ShareSettings::default();
        for (k, _, kind) in SHARE_KEYS {
            let r = ROWS.iter().find(|r| r.key == *k).unwrap_or_else(|| panic!("{k} has no row"));
            assert_eq!(r.category, 4, "{k}");
            let v = d.get(k).unwrap_or_else(|| panic!("{k} has no value"));
            match (kind, r.kind) {
                (ShareKind::Bool, Kind::Bool) => assert!(v.is_boolean(), "{k}"),
                (ShareKind::Whole(a, b), Kind::Whole(lo, hi)) => {
                    assert_eq!((*a, *b), (lo, hi), "{k}");
                    assert!(v.as_u64().is_some_and(|n| n >= lo && n <= hi), "{k}: {v}");
                }
                (ShareKind::Text | ShareKind::List, Kind::Text) => {}
                (a, b) => panic!("{k}: {a:?} vs {b:?}"),
            }
            // what the screen would write is accepted by the same check the commands use
            let sample = match r.kind {
                Kind::Bool => json!(true),
                Kind::Whole(lo, _) => json!(lo),
                _ => json!("x"),
            };
            crate::settings::normalize_share_value(*kind, sample).unwrap_or_else(|e| panic!("{k}: {e}"));
        }
        for r in ROWS.iter().filter(|r| r.key.starts_with("share.")) {
            assert!(crate::settings::is_share_key(r.key), "{} is not a share setting", r.key);
        }
    }

    #[test]
    fn the_cli_only_keys_are_rows_too() {
        for (k, _, _) in settings::CLI_ONLY_KEYS {
            assert!(ROWS.iter().any(|r| r.key == *k), "{k}");
        }
    }

    #[test]
    fn all_six_categories_have_rows() {
        for (c, (name, _)) in CATEGORIES.iter().enumerate() {
            assert!(!rows_of(c).is_empty(), "{name}");
        }
        assert_eq!(CATEGORIES[0].0, "Models");
        assert_eq!(CATEGORIES[5].0, "Advanced & About");
    }

    #[test]
    fn typed_values_are_checked_against_the_row() {
        assert_eq!(parse(Kind::Whole(1, 10), " 5 ").unwrap(), json!(5));
        assert!(parse(Kind::Whole(1, 10), "11").is_err());
        assert!(parse(Kind::Whole(1, 10), "x").is_err());
        assert_eq!(parse(Kind::OptDecimal(0.0, 2.0), "").unwrap(), Value::Null);
        assert_eq!(parse(Kind::OptDecimal(0.0, 2.0), "0.7").unwrap(), json!(0.7));
        assert!(parse(Kind::OptDecimal(0.0, 2.0), "3").is_err());
        assert_eq!(parse(Kind::Text, "やさしく").unwrap(), json!("やさしく"));
    }

    #[test]
    fn choices_cycle() {
        assert_eq!(next_choice(MODES, "ask"), "auto-edit");
        assert_eq!(next_choice(MODES, "yolo"), "ask");
        assert_eq!(next_choice(MODES, "?"), "ask");
        assert_eq!(show(&json!(true)), "オン");
        assert_eq!(show(&Value::Null), "（既定）");
    }
}
