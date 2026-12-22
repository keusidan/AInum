# AInum CLI

AInum を、ターミナルで使うコーディング／チャットのアシスタントにしたものです。Rust 製の 1 つの実行ファイル `ainum` で、Linux・macOS・Windows で動きます（同じプログラムが `arce` という名前でも入っていて、どちらで呼んでも同じように動きます）。

- OpenAI 互換の窓口ならどのモデルでも（クラウドの提供元、この端末の Ollama・llama.cpp server など）。設定するまでは、ネットワークを使わないデモのモデルが答えます。
- 作業フォルダのファイルを読み書きし、コマンドを動かし、HTTP を送る道具を持ち、危ない操作は**承認のモード**（ask / auto-edit / plan / yolo）と **allow / ask / deny の規則**で止めます。
- 対話（REPL(Read-Eval-Print Loop)）と非対話（`ainum -p`、出力は text / json / stream-json）。
- セッションの保存と再開、ターンごとの**取り消し**（`/undo`）、長い会話の**自動の要約**、**フォールバック**、MCP(Model Context Protocol) サーバー、フック、自作のスラッシュコマンド。
- **コーディングモード**（プランナーが Mermaid の図で仕事を分け、複数の開発モデルが並列・依存の順に実装）と、**秘密の扱い**（`{{secret:ID}}`、送ってよいホストの検査、伏せ字）。

## 入れる・はじめる
```bash
cargo install --path ../ainum          # ainum を入れる（リポジトリの直下では cargo install --path ainum）
ainum                                    # デモのモデルで試す
ainum providers add --id openrouter --url https://openrouter.ai/api/v1
ainum secrets set openrouter             # キーは画面に出さずに入れる
ainum providers add-model openrouter deepseek/deepseek-chat --context 131072
ainum config set model "openrouter|deepseek/deepseek-chat"
ainum
```

```bash
ainum -p "README の誤字を直して" --mode auto-edit
git diff | ainum -p "この差分をレビューして" --output-format json
```

コマンドの一覧は `ainum --help`、対話の中では `/help`。

## 全画面の表示
端末で `ainum` を起動すると、全画面で動きます（代替画面・ブラケットペースト対応。終了・Ctrl+C・パニック・SIGTERM のどれでも端末は元に戻ります）。

```
 AInum  ~/app  ⎇ main                                 provider|model  ローカル   ← 上: 場所・ブランチ・モデル
 ◆ 返信（Markdown・表・コードブロック）                                             ← 会話（末尾に追従。上へ戻ると「新しい出力」）
 ✓ edit_file  src/net.rs (+12 -2)                                                  ← 道具の呼び出しは 1 行に畳む
 ┌ 確認: run_command ─ リスク: 中 ┐                                                 ← 承認は入力のすぐ上
 ┌─────────────────────────────────────┐
 │› メッセージ（最大 6 行まで伸びる）      │
 └─────────────────────────────────────┘
 ask ローカル ctx 32% 約42 tok/s                      ? キー · Ctrl+P パレット   ← 状態の 1 行
```

- 幅 100 桁以上では、Ctrl+B で右にサイドバー（触ったファイル・計画・コンテキストの使用量）が出ます。最小の大きさは 80x24 です。
- 全画面にならないとき（標準入力／出力が端末でない・`TERM=dumb`・`--no-tui`・設定 `ui.tui = false`）は、従来の 1 行ずつの表示（REPL）で動きます。`ainum -p` は変わりません。
- 返信中に Enter を押すと、メッセージは順番待ちに入り、返信のあとで送られます（途中への差し込みはできません）。止めると、順番待ちは入力欄に戻ります。
- 色は共有のデザイントークンだけを使い、`NO_COLOR` と 256 色の端末に対応します（`theme` は `auto` / `dark` / `light`）。ブランドのグラデーション（紫→青）はトゥルーカラーの端末のスプラッシュだけです。

| キー | はたらき |
| --- | --- |
| Enter / Alt+Enter・Ctrl+J | 送る（返信中は順番待ち） / 改行（行末の `\` のあとの Enter でも） |
| Esc | 返信を止める・ポップアップを閉じる・確認を「いいえ」 |
| Ctrl+C | 返信を止める（続けてもう一度で終了。入力があれば消す） |
| Ctrl+D | 終了（入力が空のとき） |
| `/` `@` `!` | コマンドの一覧（曖昧検索）/ ファイルを選んで添付 / シェルで実行（先頭に `!`、承認なし） |
| `?`（入力が空のとき） | キー一覧 |
| Ctrl+P / Ctrl+L / F2 | コマンドパレット / モデルを選ぶ / 最近使ったモデルへ |
| Shift+Tab | 承認のモード（ask → auto-edit → plan） |
| Ctrl+B / Ctrl+O | サイドバー / 道具の出力・差分・思考をすべて開く |
| PgUp・PgDn / Home・End | 会話のスクロール / 先頭・末尾（入力が空のとき。Ctrl+Home・Ctrl+End はいつでも） |
| ↑ ↓ | 入力の履歴（先頭行・末尾行で） |
| 確認の画面 | `y` 今回だけ · `s` この実行の間 · `n` 理由を伝えて断る · `d` 全文 · `R` 断って返信を止める · Esc 断る |

日本語の入力中は、文字キーをどこにも割り当てていません（入力が空のときの `?` を除く）。幅は表示幅で数えます。

画面の中で選ぶもの（どれも同じ一覧の部品で、`/` で絞り込み、Enter で決定、Esc で戻る）:
`/model`（最近使ったものが先。Enter はこの実行だけ、Ctrl+S は既定として保存）・`/provider`（接続の確認 `t`、一覧の更新 `r`、キー `k`、URL `e`、追加 `a`。キーは伏せ字で貼り付け、`secrets.json` にだけ保存）・`/settings`（Models | Chat & Coding | Appearance | Data & Privacy | Sharing | Advanced & About。Tab でユーザー／プロジェクトの保存先。信頼していないプロジェクトには、送り先や実行するものを決める設定は書けません）・`/permissions`・`/status`・`/sessions`・`/resume`（再開。GUI の会話も同じ一覧に並び、どちらで続けても同じ会話になります）・`/share`（共有の承認と管理。下の「キーを渡さずに共有する」）。

端末だけの設定（`ainum config set ui.tui false`、`/settings` の Appearance でも）:

| 設定 | 既定 | 意味 |
| --- | --- | --- |
| `ui.tui` | `true` | `false` で全画面をやめ、1 行ずつの表示にする（`--no-tui` と同じ） |
| `ui.mouse` | `false` | マウスのホイールで会話をスクロール（オンにすると、端末の文字選択は Shift を押しながら） |

## キーを渡さずに共有する（`ainum share`）
自分の API キーで、友だちにモデルを使ってもらえます。**キーは相手に渡りません**。相手のリクエストは、あなたの端末（共有エージェント）が、あなたのキーで提供元に送り、答えを返します。間にある **relay** は待ち合わせと使用量の数え上げだけで、キーを持たず、プロンプトも保存しません（通る間は内容を見られるので、自分で動かすか信頼できる relay を選び、TLS の裏に置いてください。`ainum relay` / [`relay/README.md`](../relay/README.md)）。仕様は [`spec/collab/README.md`](../spec/collab/README.md)。

**貸す側（オーナー）**
```bash
ainum secrets set openai                                  # キーは今までどおり、自分の端末の secrets.json にだけ入る
ainum config set share.models "openai|gpt-4o-mini"        # 共有に出すモデル（既定は 0 個: 何も出ません）
ainum share owner register --relay https://relay.example.org --name "たろう"
#   招待が 1 回だけ表示されます:  ainum-collab://invite?relay=...&owner=own_...&code=ABCDE-FGHJK
ainum share owner serve                                   # 共有エージェント（動いている間だけ使われます。全画面の中でも動かせます: 下）
ainum share owner requests                                # 承認待ち（相手の名前・鍵の指紋・一言）
ainum share owner approve req_xxxx --models gpt-4o-mini --budget-tokens 200000 --period 1d --ttl 7d
ainum share owner grants | pause | resume | edit | usage | revoke <ID>
ainum share owner deny | block <リクエストID>             # block は同じ鍵からの申し込みを今後受けません
ainum share owner rotate-code                             # 招待コードを作り直す（古いコードは使えなくなる）
```
- 指紋は相手の公開鍵の短い指紋です。**別の方法（電話・対面）で本人のものか確かめてから**承認してください。
- 承認の上限は、あなたの設定の天井（`share.cap_*`）を**超えると断られます**（天井に丸めることはしません）。出していないモデルや、許していない道具（tools）も断られます。何も指定しない承認は、保守的な既定（天井まで下げたもの）になります。
- 一時停止・取り消し・期限切れは、**いま返信の途中でもすぐ止まります**（提供元への呼び出しをその場で切り、相手には理由つきのエラーで終わった返信が届きます。そこまでに使った分は使用量に数えます）。一時停止してすぐ再開しても、切れたリクエストは戻りません。上限や期限の編集は次のリクエストから効きます。取り消すと、相手のトークンは 401 になります。
- 共有エージェントはキーを、リクエストを処理するそのときにだけ `secrets.json` から読みます。ログ・状態ファイル・リレーには残りません。許可と使用量の帳簿（トークンの値は含まない）は `<データフォルダ>/share/owner-state.json` にあります。
- `ainum share owner serve` は 1 つしか動きません（二重に動くと帳簿がずれるため、ロックで断ります）。リレーが落ちても、つなぎ直しを自分で続けます（待ち時間は設定で変えられます）。

**借りる側（ゲスト）**
```bash
ainum share join "ainum-collab://invite?relay=...&owner=own_...&code=ABCDE-FGHJK" --note "花子です。家のPCで試したい"
#   オーナーが承認するまで待ちます（Ctrl+C でやめても、あとで `ainum share join` に同じ招待で続きができます）
ainum share status                                        # 残りの予算・期限・状態
ainum -m "shared-taro|gpt-4o-mini" -p "こんにちは"        # ふつうのプロバイダとして使えます（読み取り専用: キー欄はありません。id は ainum share status に出ます）
ainum share leave
```
- 参加が済むと、プロバイダ「共有: <オーナーの名前>」（id は `shared-` ＋ 名前の英数字。英数字がない名前は `shared-owner`）が自動で入ります。モデルの一覧はオーナーが許したものだけです。
- もらったトークン（`agt_...`）は、すぐ `secrets.json` に入り、画面やログには出ません。失くしたときは、オーナーが取り消して承認し直します。
- 共有のプロバイダを再び共有に出すことはできません。

**全画面の中で**: `/share` で、承認待ち（相手の名前・鍵の指紋・一言。`y` テンプレートで承認 / `e` 上限を直して承認 / `n` 断る / `b` 断って今後も受けない）、共有中の許可（使用量・`p` 一時停止と再開 / `e` 上限を直す / `u` 使用量 / `r` 取り消し（もう一度で確定））、借りている共有が見られます。`s` で共有エージェントを全画面の中で動かし・止め、`/share serve` / `/share stop` でも同じです。`share.serve_in_tui = true` なら、全画面を開くと自動で動き、リクエストが届くと通知が出ます。

**設定**（`ainum config get|set share.<名前>`、`/settings` の Sharing。**ユーザーの設定ファイルにだけ**書けます。プロジェクトの `.ainum/settings.toml` では共有を動かせません）:

| 設定 | 既定 | 意味 |
| --- | --- | --- |
| `share.relay_url` | （空） | 登録するリレー（`--relay` で上書き） |
| `share.owner_name` / `share.guest_name` | （空）= ユーザー名 | 相手に見せる名前 |
| `share.serve_in_tui` | `false` | 全画面を開くと共有エージェントも動かす |
| `share.models` | `[]` | 共有に出すモデル（`プロバイダ\|モデル`）。ほかは出ません |
| `share.cap_budget_tokens` / `cap_requests_per_minute` / `cap_concurrency` / `cap_ttl_secs` | 1,000,000 / 60 / 4 / 7 日 | 1 件の許可の天井。承認はこれを超えられません |
| （承認の初期値。設定ではありません） | 400,000 トークン（許可の間ずっと。日ごとにはもどりません）/ 60 / 4 / 7 日・ツール off・モデルは相手が求めた 1 つ | 承認の画面とコマンドが最初に出す値です。直して承認できます。天井より大きくはならず（天井が低ければその値まで下げて出します）、天井そのものは上の行のまま変わりません |
| `share.cap_allow_tools` | `false` | 道具（tools）を許可できるか |
| `share.assumed_max_tokens` | 4096 | `max_tokens` のないリクエストの見積り |
| `share.reconnect_initial_ms` / `reconnect_max_ms` / `reconnect_jitter_percent` | 1000 / 60000 / 20 | 再接続の待ち（指数・ばらつき付き） |
| `share.connect_timeout_secs` / `socket_idle_secs` / `http_timeout_secs` | 15 / 120 / 30 | 接続・無音・リレー API の待ち時間 |
| `share.upstream_connect_timeout_secs` / `upstream_idle_timeout_secs` | 15 / 120 | 提供元への接続・無応答の待ち時間 |
| `share.guest_poll_secs` / `guest_poll_timeout_secs` | 3 / 900 | 参加の返事を見に行く間隔・待つ時間 |
| `share.spool_poll_ms` / `state_save_secs` / `heartbeat_secs` | 250 / 15 / 5 | エージェントのコマンド受け渡し・帳簿の保存・生存の印 |
| `share.state_dir` | （空）= `<データ>/share` | 共有の状態の置き場所 |
| `share.request_stream_usage` | `false` | ストリームの使用量を提供元に求める |

注意: 小さい予算（数千トークン）では、`ainum` のふだんの送信（システムプロンプトと最大出力の見積り）が 1 回で予算を超えると見なされ、`budget_exceeded`（429）になります。目安として、1 件の予算は 50,000 トークン以上にしてください。署名（`--require-signature`）は、今の `ainum` の標準のプロバイダ接続では付けられないので、付けると標準の接続からは使えなくなります。

## 開発
```bash
cargo build
cargo test                       # 単体テストと、偽のサーバーに対する結合テスト（tests/e2e.rs）、疑似端末での全画面のテスト（tests/tui_pty.rs、python3 が要ります）
cargo clippy --all-targets       # 警告 0 に保つ
cargo fmt
```
