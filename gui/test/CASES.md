# AInum GUI — test case catalogue

What every feature of the app promises the user, one case per row. Each case has an ID (`AREA-NNN`) and at least
one test whose description starts with that ID; `test/cases_catalog_test.dart` fails when a case has no test or a
test names an ID that is not here. Run everything with `flutter test` in `gui/`.

How to use it:

- **Changing a feature:** find its area below, change the rows that no longer hold, and change or add their tests.
- **Adding a feature:** add rows with the next free numbers of the area (never reuse a number that was removed), then
  write the tests, each starting with its IDs: `testWidgets('CHAT-031 CHAT-032 a long paste …', …)`.
- **A bug:** add a row for what the app should have done, and a test with its ID that fails before the fix.
- A test can cover several cases, and a case can have several tests. Tests without an ID are allowed for details
  that are not a promise to the user (helpers, formats).

Columns: **Case** is the situation and what the user does; **Expected** is what they see or get.

## CHAT — chat

The conversation view: messages, thinking, tools, questions, stop and retry, errors, the token line, scrolling. New tests: `test/cases/chat_cases_test.dart`.

| ID | Case | Expected |
|---|---|---|
| CHAT-001 | An empty conversation | 「AInum」 and one greeting line for the time of day (late night, early morning, morning, afternoon, evening, night), a fifth of the way down at the left |
| CHAT-002 | The empty chat stays on screen while the user types | The greeting keeps the same line; it does not change on every rebuild |
| CHAT-003 | The first message is sent | The greeting screen goes and the messages take its place |
| CHAT-004 | A message of the user | A full pill at the right, at most 86 % of the column wide |
| CHAT-005 | A message of the user in the light theme | The pill keeps the light theme's own flat bubble colour |
| CHAT-006 | A message of the user with its time | The time (HH:MM) is written above the pill |
| CHAT-007 | A message sent with files | A chip with each file name under the text; the chips cannot be removed |
| CHAT-008 | A reply | Plain text over the whole width at 15 px, semi-bold, line height 1.75; no name, role, bubble or model button |
| CHAT-009 | A reply in Markdown | Headings, bold, italic, strike, `code`, lists (nested, numbered, check boxes), quotes, rules, tables and code blocks are drawn, with no marks left and no overflow |
| CHAT-010 | A link in a reply (`[text](address)` or a bare address) | It is underlined in the accent colour and opens in the browser when tapped; other text is not tappable |
| CHAT-011 | A link that is not a web address (intent:, file:, javascript: …) | It is not opened; only http and https open |
| CHAT-012 | A table wider than the screen | The table scrolls sideways; nothing overflows |
| CHAT-013 | Markdown that is still being written (an open bold, half a table) | It shows as typed so far and nothing throws |
| CHAT-014 | A long quote (80+ characters or 3+ lines) or a code block | It has a 「コピー」 button; a short quote has none |
| CHAT-015 | 「コピー」 of a quote | The text goes to the clipboard without the `>` marks |
| CHAT-016 | Tapping the header of a code block | It folds; the header then says the language and 「N行」; another tap opens it |
| CHAT-017 | A code block that is still being written | It is open and its header says 「生成中…」; the word goes when the block is closed |
| CHAT-018 | 長いコードブロックを折りたたむ行数 is set (e.g. 10) and a finished block is longer | The block starts folded with its line count; a shorter block stays open |
| CHAT-019 | An open code block of more than 14 lines | 「折りたたむ」 and 「コピー」 are at its end as well; 「折りたたむ」 folds it. A short block has its buttons in the header only |
| CHAT-020 | 「コピー」 of a code block | The code goes to the clipboard and 「コピーしました」 shows |
| CHAT-021 | A finished HTML block (表示の高さ above 0) | It offers 「表示」 (the page under the code) and 「ブラウザ」; a block still being written offers neither |
| CHAT-022 | 「コピー」 under a finished reply | The reply as written (with its Markdown) goes to the clipboard and 「コピーしました」 shows |
| CHAT-023 | A conversation with several replies | 「再試行」 is under the last reply only; every reply has 「コピー」; a reply that asks a question has no 「再試行」 |
| CHAT-024 | Tapping 「再試行」 under the last reply | The same request is sent again (without the old reply) and the new reply takes the old one's place |
| CHAT-025 | A reply that is being written | It has no 「コピー」 and no 「再試行」 until it ends |
| CHAT-026 | The model thinks | A header with the logo mark counts the seconds (「考えています… 12秒」) while the thought streams in under it; afterwards 「思考（12.3秒）」, and a tap on the header folds and opens it |
| CHAT-027 | How long the model thought | Under 10 s one decimal (「3.4秒」), then whole seconds (「12秒」), from a minute 「1分05秒」 |
| CHAT-028 | 思考の内容を開いたまま表示 is off | A finished thought is folded; while the model thinks it is open |
| CHAT-029 | A thought with no time kept | Its header says 「思考プロセス」 |
| CHAT-030 | A long thought | It is in a box of limited height that scrolls (190 while thinking, 340 after), so the answer stays near |
| CHAT-031 | A reply has started and nothing has arrived yet (思考 on) | A card says what goes on (「考えています…」, 「検索しています…」 or 「回答を生成しています…」) with three steps (入力を受け付けました, the middle step, 回答を書いています); it goes when the first words arrive |
| CHAT-032 | The arrow of that card | It folds the steps (「詳細を折りたたむ」) and opens them again (「詳細を開く」) |
| CHAT-033 | 思考 is off and a reply starts | The waiting card is not shown |
| CHAT-034 | A reply that used tools | One line 「ツールを N 回使いました」 with an arrow: open while the reply is written, folded afterwards; a tap opens or folds it |
| CHAT-035 | Some tools failed | The line counts them (「ツールを 2 回使いました（失敗 1）」, while writing 「ツールを使っています（2 回・失敗 1）」) and is amber |
| CHAT-036 | A tool result | The site it came from leads the line in its own colour (`huggingface.co · …`), with no icon |
| CHAT-037 | A tool result with sources | Its card opens with a tap to list each source's title and address; each opens in the browser |
| CHAT-038 | A tool waits for approval | 「この道具を実行しますか？」, the server and tool name, the arguments one to a line, a long one folded with 「全文を見る（N 文字）」 / 「閉じる」 |
| CHAT-039 | The three buttons of the approval card | 「実行する」, 「実行する（この道具は次から確認しない）」 and 「やめる」; each answers once, and every button is dead after the first press |
| CHAT-040 | 「やめる」 | Nothing claims that something runs |
| CHAT-041 | 「実行する」 | The button says 「実行しています…」 and cannot be pressed again |
| CHAT-042 | A command waits for approval | 「このコマンドを実行しますか？」, `$ command`, 「場所: … ・最大 N 秒」, and why it asks when it asks after reading from outside |
| CHAT-043 | A tool with no arguments waits for approval | The card says 「（引数なし）」 |
| CHAT-044 | The command line asks for approval | Its title, detail and reason are shown, with warnings for 作業フォルダーの外 and 秘密の値; a 「やめる」 carries the typed reason to the model |
| CHAT-045 | In the chat, 「実行する」 on the approval card | The card goes, the tool runs, its line is added to the reply, and the model goes on with the result; a tool that throws is told to the model as a failure |
| CHAT-046 | 「実行する（この道具は次から確認しない）」 | The tool runs and is not asked about again (listed in the settings, where it can be taken out); 「実行する」 alone remembers nothing |
| CHAT-047 | The model asks a question with one choice and no free text | The options are chips; a tap answers at once (no 「決定」), the answer shows as the user's message and the reply goes on |
| CHAT-048 | A conversation that waits for an answer is opened again | The question card is shown again and can be answered |
| CHAT-049 | A question with several choices | Each option is 「☐ A」 / 「☑ A」 and toggles; 「決定」 is dead until one is picked and sends all picked, joined with 「, 」 |
| CHAT-050 | A question that takes free text, with an option picked | A 「自由入力」 field; a tap only picks; 「決定」 or the keyboard's done key sends the pick and the typed text |
| CHAT-051 | A question that takes free text, with only text typed | 「決定」 wakes and sends the text |
| CHAT-052 | A reply is being written | The send button is 「停止」 (a square); it stops the reply, what was written stays, and the send button comes back |
| CHAT-053 | A reply the user stopped | 「返信を止めました」 with 「途中から続行」 and 「最初から」; the reply ends as cancelled |
| CHAT-054 | A reply that finished, or that was cut by the token budget | No 「続行」 banner (a cut reply goes on by itself) |
| CHAT-055 | 「途中から続行」 | The same reply goes on from where it stopped: still one reply, with the earlier text and the new |
| CHAT-056 | 「最初から」 | The stopped reply is thrown away and written again |
| CHAT-057 | 「停止」 before the request is sent (tools still being listed) | The stop is kept and the reply ends before anything is sent |
| CHAT-058 | 「停止」 while a tool runs | The reply ends after the tool, without asking the model again |
| CHAT-059 | Text is typed while a reply is written | 「割り込む」 appears beside 「停止」; with nothing typed it is not there |
| CHAT-060 | 「割り込む」 | The text is queued as a chip 「次の区切りで伝える: …」 (trimmed), the input empties |
| CHAT-061 | The ✕ of a queued chip | The text is taken back before the model reads it |
| CHAT-062 | Queued texts | They reach the model at the next break between two tools, as one message; if the reply ends first they are sent as the next message |
| CHAT-063 | A reply is going on | The run status says the step, a line more, the numbers (requests, tools) and a clock that counts every second |
| CHAT-064 | The reply is over | One quiet line with the totals and the time it took; nothing spins |
| CHAT-065 | A reply that sent no request | No run status line |
| CHAT-066 | A reply fails with nothing written | The reason in red under the reply with 「再試行」, which asks again; the red line goes when the reply comes |
| CHAT-067 | A reply fails after writing part (text, tools or thought) | The reason in red with 「途中から続行」 and 「最初から」 instead of 「再試行」; what was written stays |
| CHAT-068 | The app has a notice (e.g. a model too small for the agent) | It is an amber line in the chat |
| CHAT-069 | A reply that is empty after thinking | It is asked again once, and says so when it stays empty |
| CHAT-070 | A reply that spent its tokens on thinking | It says the limit was reached and is not asked again |
| CHAT-071 | The model calls the same tool with the same arguments three times in a row | It is stopped with a Japanese reason that says where the limit is raised (0: no limit); different arguments are never stopped |
| CHAT-072 | Above the input | 「約 N トークン」 (what the next request would cost, what is typed included); a tap opens the parts 「（会話・入力・指示・道具）／文脈 N（N%）」, another tap closes them |
| CHAT-073 | The request takes 80 % of the context or more | The short line says the share in words: 「（文脈の 85%）」 |
| CHAT-074 | Numbers on the token line | Grouped digits (12,340); the context part only when the context is known |
| CHAT-075 | The request takes 80 % of the context / more than all of it | The token line is amber / red |
| CHAT-076 | 「会話を要約する」 | Shown only when there is an earlier part to summarize and nothing runs; it summarizes at once, says 「会話の前半を要約しています…」 then what it did; a model that gives no summary leaves the conversation as it was |
| CHAT-077 | The line above the input | Who answers (a dot and provider · model) and, for an online provider, 「（外部送信）」; with no provider 「ローカルモデル未接続 · デモ応答のみ」 |
| CHAT-078 | A conversation is opened, or a new message or reply comes | The chat shows the newest message at the bottom |
| CHAT-079 | The user scrolled up while a reply comes in | The view stays where the user is reading; scrolled back to the bottom, it follows the reply again |
| CHAT-080 | Coming back to the chat from another page | The newest messages are shown, not the top |
| CHAT-081 | The text of the messages | It can be selected, to copy a part of it |
| CHAT-082 | 「停止」 and 「割り込む」 on a phone / on a wide window | On a phone 「停止」 is 48 × 48 and 「割り込む」 48 tall; on a wide window 「停止」 is 40 × 40 |
| CHAT-083 | The command line asks for approval and the user presses 「拒否して止める」 | The command line gets a no (with the reason typed on the card), then the reply is stopped |
| CHAT-084 | 「元に戻す」 under the last reply that used tools, in a chat on the command line (PC, Android) | The command line puts back the files of the last turn that changed any (as `/undo`) and tells the model; a line says which files, or 「元に戻すファイルの変更はありません」; the app's own loop (iOS, browser) shows no 「元に戻す」 |
| CHAT-085 | The token line in a chat on the command line (PC, Android) | Its parts are the command line's own count (`/context`): 指示 and 道具 are its instructions and tool definitions (MCP servers' too), 会話 the conversation it keeps, 文脈 the model's window; counted again when the conversation or the model changes |
| CHAT-086 | A tool card of a chat on the command line, tapped | It opens to what the tool did: the change to a file as a diff (added lines green, removed lines red), all a command printed (the last 20,000 characters), or the plan's steps as a checklist (✓ done, ▶ going on, ・ to do); a card with nothing more does not open |
| CHAT-087 | A chat on the command line asks to approve a call it can save (a command, a file path, an MCP tool) | The card also offers 「実行する（保存して今後は確認しない）」; it is answered as `acceptAlways`, and the command line keeps it as an allow rule or a trusted tool. A call it cannot save (a settings change, outside the folder, with a secret) does not offer it |
| CHAT-088 | The model on the command line asks with several choices, or with choices only | The card lets the user tick several (they reach the model joined with ", "), or offers no typed answer when only the choices are allowed; a question with no choices always takes a typed answer |
| CHAT-089 | A chat with MCP tools (or the app's less-used tools: web_search, get_weather, get_time, http_request, show, phone, ci_status, add_provider), 探して呼ぶ on | The request lists them one line each in the instructions instead of their definitions; the model loads one with tool_search (names, or words to look for: the best 5) and from the next request it is sent in full and called directly; a held-back tool called by its name runs with the same checks (a writing tool still waits for its card) and is loaded; mcp_call calls one without loading it; the old mcp_find / mcp_describe are answered as tool_search |
| CHAT-090 | The token line in a chat with held-back tools | Only what is sent is counted: a held-back tool is its line in 指示, a loaded one is in 道具 |
| CHAT-091 | A conversation whose model loaded tools is closed and opened again, or summarized | Opened again, the loaded tools are still sent in full; after a summary they are held back again (the model searches again) |

## COMP — composer

The input box and its tools under it. New tests: `test/cases/chat_cases_test.dart`.

| ID | Case | Expected |
|---|---|---|
| COMP-001 | The composer | One pill with 「メッセージを入力」, the text-only tools 「+」 「モデル」 「思考」 「検索」 「分担」 (no icons) and a round send button at the right |
| COMP-002 | Nothing typed / text typed | The send button is dim and does nothing / it is lit and sends |
| COMP-003 | Only spaces and line breaks are typed | The send button stays dim and nothing is sent |
| COMP-004 | Text typed and 「送信」 | The text shows as the user's message as typed, the input empties, the reply comes |
| COMP-005 | A long text | The input starts as one line and grows up to five lines, then scrolls |
| COMP-006 | On a computer, Enter | Sends the text |
| COMP-007 | On a computer, Shift+Enter | Does not send (a new line) |
| COMP-008 | On a computer, Enter that confirms a word of the input method (IME) | Does not send |
| COMP-009 | On a phone, Enter | A new line: nothing is sent |
| COMP-010 | More than 4000 characters typed or pasted | The input keeps the first 4000; no counter is shown |
| COMP-011 | The input has the focus | The pill's border turns to the focus colour with a 3 px ring |
| COMP-012 | Typing in the input | The keyboard's suggestions, autocorrect and learning work |
| COMP-013 | Text typed and not sent, then another page opened and the chat again | The text is still in the input |
| COMP-014 | Text typed while a reply is written | It stays in the input after the reply ends, and is not sent by itself |
| COMP-015 | 「+」 and a file picked | A chip with the file name sits in the input; a file alone can be sent |
| COMP-016 | The ✕ of a chip in the input | The file is taken away |
| COMP-017 | Files sent without text | The message says 「ファイルを添付しました。」 with a chip per file; the input empties |
| COMP-018 | A file is sent | Its text goes to the model in `<file name="…">`; a picture goes as a picture |
| COMP-019 | A picture for a model that takes no pictures | Refused with 「… は画像です。いまのモデルは画像に対応していません（…「画像を送る」をオンに…）」; no chip |
| COMP-020 | A picture (found by its bytes, whatever its name) for a model that sees | Added as a chip and sent as a picture |
| COMP-021 | A picture larger than the limit | Refused with its size and the limit (「設定で変えられます」) |
| COMP-022 | A file that is neither text (UTF-8) nor a picture | Refused with 「… はテキストでも対応する画像でもないため、読めませんでした」; any other file is read as text (a BOM dropped) |
| COMP-023 | More files than the limit (5 by default) | The first ones are added; 「添付できるのは5ファイルまでです（設定で変えられます）」 |
| COMP-024 | A file that cannot be read | 「… を読み込めませんでした」; nothing is added |
| COMP-025 | Files in the input while a reply is written, and 「割り込む」 | 「ファイルの添付は、返信が終わってから送れます」; nothing is queued and the files stay |
| COMP-026 | Files in the input | The token line counts their text as what is typed (入力) |
| COMP-027 | 「モデル」 on a wide window | It says the name of the model of this conversation |
| COMP-028 | 「モデル」 on a phone | It is lit green without the name; its hint is 「この会話のモデル: …」 |
| COMP-029 | Tapping 「モデル」 | The model picker of this conversation opens (「この会話のモデル」); with no provider saved, the models page |
| COMP-030 | 「思考」 | It says the step in use (「50%」, 「オフ」, 「自動」, 「高」, 「未設定」…) and is lit while the model thinks |
| COMP-031 | Tapping 「思考」 | A slider and 「詳細」 open under the tools; another tap closes them |
| COMP-032 | 「詳細」 for an online model | The menu chooses 考える量 and 送り方, and says when nothing is sent |
| COMP-033 | 「詳細」 for the device model | The menu has the 思考する switch and the 速度⇔精度 slider |
| COMP-034 | The slider for an online model whose format names the levels | Its steps are 「オフ」 「自動」 and the levels; the step let go of is saved to the model |
| COMP-035 | DeepSeek and Z.ai | The levels are 低・高・最大 (no 中) |
| COMP-036 | A model with no format | The slider is greyed out, says 「未設定」, and a tap opens the menu |
| COMP-037 | Nothing tells how thinking is sent | The menu says to choose by hand |
| COMP-038 | A known address | The way is guessed and the slider moves; a way chosen by hand is kept |
| COMP-039 | The slider for the device model | It is 速度⇔精度; the fast end says 「オフ」 |
| COMP-040 | 思考の内容を開いたまま表示 in 「詳細」 | The switch is saved and decides whether a finished thought is open or folded |
| COMP-041 | 「モデルの詳細設定」 in 「詳細」 of an online model | The menu closes and the model's settings open |
| COMP-042 | 「試して判定」 | Before: it says each try costs API use. While: 「試しています…」 and 「「…」で試しています…」. When no way returned thinking: an amber 「どの送り方でも思考が返りませんでした。…」 |
| COMP-043 | Tapping 「検索」 | The search turns on / off, 「検索をオン」 / 「検索をオフ」 shows, and it is lit green while on |
| COMP-044 | Tapping 「分担」 when it is off and plan and coding are not chosen | It turns on, 「plan と coding のモデルを選んでください」, and the settings open where they are chosen |
| COMP-045 | Tapping 「分担」 when it is on | It turns off and 「分担モードをオフ」 shows; the chat stays |
| COMP-046 | The tools and the send button on a phone | Each is at least 48 × 48 (the send button 48, 40 on a wide window) |
| COMP-047 | A large text size (over 1.25×) | The send button goes on a line of its own at the right, under the input; nothing overflows |
| COMP-048 | The pointer rests on a tool | 「ファイルを添付」, 「この会話のモデル: …」, 「思考の量（…）」, 「分担モード：…」, 「送信」 |
| COMP-049 | A screen reader | The send button reads 「送信」, a button that is off until something is typed; while a reply is written 「停止」 |
| COMP-050 | Long files are attached | Each file and all of them together are cut to the limits, and the model is told how much was left out |
| COMP-051 | 「権限」 beside 分担, in a chat on the command line (PC, Android) | It shows what the tools may do without asking (確認する, 編集は自動, 計画だけ, すべて許可; at first the command line's `mode`); a tap goes to the next in that order, says what it means, and the next turns run with it until the app ends. The app's own loop (iOS, browser) has no 「権限」 |
| COMP-052 | A `/` typed at the start of the input | A list of the commands that start with what is typed shows over the input (48 tall on a phone): /new, /compact, /context, /export everywhere, and in a chat on the command line /undo, /mode and its own; a tap puts `/name ` in the input; sending runs the command (/context says the parts, /new starts a conversation) and nothing goes to the model. A `/` text that names no command (`/etc/hosts を読んで`) is a message |
| COMP-053 | /init, /memory and the custom commands (`.ainum/commands/*.md`) in a chat on the command line (PC, Android) | They are listed from the command line; /init and a custom command send the message they stand for (its `$ARGUMENTS` filled in) while the chat shows what was typed; /memory text adds `- text` to AGENTS.md at the project's root and says where |
| COMP-054 | `@` typed at the start or after a space, in a chat on the command line (PC, Android) | The files of the working folder whose path holds what follows the `@` (those whose name starts with it first; what `.gitignore` leaves out is left out) show over the input; a tap puts `@path ` in its place, and the command line attaches that file when the message is sent. An `@` inside a word (a mail address) offers nothing; the app's own loop (iOS, browser) offers no files |
| COMP-055 | 「フォルダー」 beside the tools, in a chat on the command line on a PC | It names the conversation's folder (ワークスペース at first); its sheet: 「変える」 picks a folder the next turns work in (the command line keeps it, and an opened conversation gets it back), 「ワークスペースに戻す」, 「フォルダーを足す」 / 「外す」 for folders the tools may use too (`--add-dir`), and 「このプロジェクトを信頼する」 (`ainum trust`). A phone, iOS and the browser have no 「フォルダー」: they work in the workspace |

## HIST — history (drawer, sidebar and page)

The history is a drawer below 1200 dp (the header's menu button opens it), a sidebar from 1200 dp, and the page 「チャット履歴」 behind 「すべて表示」. The app has no renaming and no "clear all" control; titles come from the first question or the model.

| ID | Case | Expected |
|---|---|---|
| HIST-001 | Below 1200 dp (phone or desktop window), tapping the menu button | The history comes in from the left as a drawer over a dimmed page, 340 wide (no wider than the screen) |
| HIST-002 | The drawer is open, at any width below 1200 dp (390, 700, 1000, 1100) | Its close button (the menu icon turned upright) sits exactly where the menu button was |
| HIST-003 | The drawer is open; tapping the close button, or tapping the dimmed page beside it | The drawer closes; nothing else changes |
| HIST-004 | The drawer is open; pressing the system back | The drawer closes and the app stays on the same page |
| HIST-005 | A screen narrower than the drawer (320 wide) | The drawer takes 92 % of the width and nothing overflows |
| HIST-006 | A window 1200 dp or wider | The history stays open as a 300-wide sidebar at the left; there is no menu button and no close button; the column keeps its 820 width beside it |
| HIST-007 | The window is made narrower than 1200 dp while the sidebar shows | The sidebar goes and the menu button (with the drawer) comes back |
| HIST-008 | Opening the drawer, or looking at the sidebar | Title 「履歴」, the 「新しい会話」 button, the search box 「履歴を検索」, the rows, and at the bottom 「すべて表示」 and the version line; the pages of the menu bar are not repeated |
| HIST-009 | Nothing has been saved yet | The list says 「履歴はまだありません」 |
| HIST-010 | Several saved conversations | One row each, newest first, showing the title on one line (a long title ends in …) and the time as MM/DD HH:MM |
| HIST-011 | Tapping a row | That conversation opens in the chat with all its messages, and the drawer closes |
| HIST-012 | A conversation is open in the chat | Its row is lit (highlighted background, bolder title); on another page (models, 生成物) no row is lit |
| HIST-013 | Typing a word that is in a title (any letter case) | Only the conversations whose title or messages match stay listed |
| HIST-014 | Typing a word that is only in a message (e.g. an answer) | That conversation is listed with the matching line under its title, the matched part lit; the [ ] marks are not shown; one line per conversation even with several matches |
| HIST-015 | Typing a word that matches nothing (「ぶどう」) | 「「ぶどう」に一致する会話はありません」 |
| HIST-016 | Something is typed in the search; tapping 「検索をクリア」 (×) | The box empties and the whole list comes back; the × shows only while something is typed |
| HIST-017 | Typing only spaces in the search | Treated as empty: the whole list, newest first, and no × |
| HIST-018 | Tapping 「新しい会話」 in the drawer | The drawer closes and the chat is empty, ready for a new conversation |
| HIST-019 | Tapping 「新しい会話」 in the sidebar while another page (生成物) is open | The app goes back to the chat page, which is empty and has no conversation id |
| HIST-020 | A long press on a row (phone) | A small menu with 「消去」 appears at the row; the conversation is not opened; there is no delete button on the row itself |
| HIST-021 | A right click on a row (mouse) | The same 「消去」 menu appears at the pointer |
| HIST-022 | Choosing 「消去」 | A question 「この会話を消去しますか？」 names the conversation (cut at 40 characters with …) and says 「元に戻せません」; 「やめる」 keeps it |
| HIST-023 | Answering 「消去」 to that question | The conversation is gone from the list and from the saved data |
| HIST-024 | Deleting the conversation that is open in the chat | The chat is emptied (a new conversation), not left showing deleted messages |
| HIST-025 | Deleting a conversation while its reply is still being written | The reply stops, the conversation is removed, and the stopped reply does not save it again |
| HIST-026 | A screen reader on a row | The row offers 「消去」 as an action |
| HIST-027 | A conversation is being answered, on screen or in the background | Its row shows 「生成中」 next to the time; it goes when the reply ends |
| HIST-028 | Leaving a conversation while it answers (新しい会話) | It keeps answering in the background, is saved when done, and opening it again shows the question and the finished reply |
| HIST-029 | Tapping the row of a conversation that is answering in the background | It comes to the screen as it is, still answering (not a saved copy) |
| HIST-030 | The first answer of a new conversation with an online model (title setting on) | The row shows the first question as the title until the model's short title arrives, then the model's title (without quotes); later answers do not ask again; with the setting off or the device model, no title is asked for |
| HIST-031 | Tapping 「すべて表示」 | The drawer closes and the history page opens; the menu bar is there to go back |
| HIST-032 | The history page | Heading 「チャット履歴」, 「新しい会話」, the search box 「履歴を検索」 and every conversation as a row with title and time |
| HIST-033 | The history page with nothing saved | 「履歴はまだありません」 and no copy button |
| HIST-034 | Searching on the history page | It filters like the drawer, says 「「…」に一致する会話はありません」 when nothing matches, and 「検索をクリア」 brings all rows back |
| HIST-035 | Tapping a row on the history page | That conversation opens in the chat page |
| HIST-036 | Long press → 「消去」 → 「消去」 on the history page | The question is asked first; then the row is gone and the page stays open |
| HIST-037 | Tapping 「この会話をコピー（Markdown）」 on the history page (after a search) | The listed conversations (only those) are put on the clipboard as Markdown: `# title`, then `## User` / `## Assistant` sections |
| HIST-038 | Where the dark-mode switch is | In the sidebar and in the drawer of a desktop window; not in a phone's drawer (it is in the phone's settings sheet) |
| HIST-039 | Searching after a conversation was deleted | A deleted conversation never shows up in the results, even if its messages match |
| HIST-040 | The drawer at every size (360 to 1920 wide) and text size up to 2× | Nothing overflows; the bottom part scrolls instead of pushing the list away |
| HIST-041 | Sending the first message of a new conversation | Once saved it is at the top of the list, titled with the first question, and lit as the open one |
| HIST-042 | Tapping 「Markdown で保存」 on the history page | A save dialog offers one Markdown file of the listed conversations (named after the title when there is one; else `ainum-conversations.md`); 「Markdown で保存しました」 once saved, nothing when the dialog is closed |

## NAV — layout and navigation

The shell: header, menu bar at the bottom, the column, the sidebar, themes, text size, toasts, the notice of an interrupted reply. Widths: phone < 600, centred column from 900, sidebar from 1200.

| ID | Case | Expected |
|---|---|---|
| NAV-001 | The app on a phone (411 wide) | The header has the menu button, the AInum logo and who answers; the menu bar at the bottom has チャット, モデル, 生成物, 設定; no sidebar |
| NAV-002 | Window widths 390, 899, 900, 1280, 1920 | Below 900 the page column is the whole width; from 900 it is 820 wide, centred, with a line at each side; the menu bar is as wide as the column |
| NAV-003 | A window 1200 dp or wider | The history sidebar at the left, the 820 column beside it, no menu button |
| NAV-004 | The exact breakpoints 599/600, 899/900, 1199/1200 | 599 is a phone (48 dp menu button), 600 is not (40 dp); the column centres from 900; the sidebar appears from 1200 |
| NAV-005 | The menu bar | Four items in this order, each an icon over its name, at least 48 tall, at the bottom of the window; each opens its page; the open one is lit (ink colour, bold) and the others muted |
| NAV-006 | Tapping the item of the page that is already open | Nothing changes (the open conversation stays) |
| NAV-007 | A screen reader on the menu bar | Each item is a button read by its name; the open one is read as selected |
| NAV-008 | Phone: tapping 設定 | A sheet comes up from below over the chat (the page stays チャット) with 「設定」, 「閉じる」, the dark-mode switch, the seven settings pages (name and a line each, same order as the settings screen) and the version; 「閉じる」 closes it |
| NAV-009 | Phone: tapping a page in the settings sheet | The sheet closes and that settings page opens |
| NAV-010 | Wide window: tapping 設定 | The settings page opens directly (no sheet); チャット comes back to the chat |
| NAV-011 | A window between 600 and 1199 dp: tapping 設定 | The settings page opens, not the sheet (599 still gets the sheet) |
| NAV-012 | The browser version | The menu bar has no モデル (no device model); every other page opens |
| NAV-013 | An online model is in use | The header shows a green dot and 「provider · model」 (e.g. 「Gemini · gemini-2.5-flash」) |
| NAV-014 | No model connected / the last reply failed | The dot is grey / red |
| NAV-015 | No provider saved | The header says 「ローカルモデル未接続」; tapping it opens the models page |
| NAV-016 | A provider is saved; tapping the model in the header | On the chat it opens 「この会話のモデル」 (this conversation's model); on another page it opens 「モデルを選ぶ」 (the app's model) |
| NAV-017 | A screen reader / the pointer on the model in the header | It reads 「モデル: provider · model」 as a button; the tooltip says who answers and 「（外部送信）」 for an online model |
| NAV-018 | A very long model name on a small phone (360 wide) | The name stays on one line and ends in …; nothing overflows |
| NAV-019 | A phone with a large text (over 1.15×) | Who answers moves to a line of its own under the logo; at normal size it is beside the logo |
| NAV-020 | The menu button | Read as 「メニュー（会話履歴）」; 48 dp on a phone, 40 dp on a desktop |
| NAV-021 | The header | Has no 「消去」 and no 設定 icon (設定 is in the menu bar, 消去 on the history rows) |
| NAV-022 | The name in the header | The AInum logo, read as 「AInum」; the dark theme uses the copy with light letters, the light theme the normal one; the old name is not shown |
| NAV-023 | Turning the dark-mode switch (drawer on a desktop, settings sheet on a phone) | The theme changes at once and the choice is saved |
| NAV-024 | A screen reader on the dark-mode switch | One node 「ダークモード」 with its on/off state (the text beside it is not read twice) |
| NAV-025 | Choosing a colour theme (theme name) in the settings | The page changes at once and the choice is saved |
| NAV-026 | A theme with no light side (dracula) in light mode; an unknown theme name | The dark theme is used; an unknown name falls back to AInum's colours; a derived light theme keeps its filled things dark and readable |
| NAV-027 | The drawer or a sheet is open | The page behind is dimmed (72 % black on the dark theme) |
| NAV-028 | Changing the text size in the settings | Every text of the app scales at once; the size is saved (typed freely 50–300 %, with chips) |
| NAV-029 | The system text size is 1.2× and the app's is 1.5× | The text is drawn at 1.8× (the app's size comes on top of the system's) |
| NAV-030 | Every page, drawer and sheet at 360–1920 wide, text 1.0×–2.0×, dark and light | Nothing overflows and nothing throws |
| NAV-031 | The app shows a toast (e.g. 「コピーしました」) | The text appears above the menu bar and goes after about 2 seconds; a new toast replaces the old one and gets its own 2 seconds |
| NAV-032 | A toast is showing over a button | The toast does not take the taps |
| NAV-033 | The main button and the other buttons | The main button is a light fill with black text on the dark theme (dark fill, white text on light); the others are bordered |
| NAV-034 | The last session ended in the middle of a reply | A notice 「前回の返信が途中で止まりました：「title」」 with 「続きから」, 「最初から」 and 「破棄」; 「破棄」 removes the notice, opens nothing, and the notice is not offered again |
| NAV-035 | Tapping 「続きから」 on that notice | The conversation opens in the chat and the reply goes on; the notice goes |
| NAV-036 | Tapping 「最初から」 on that notice | The conversation opens and its last reply is written again from the start |
| NAV-037 | Going to モデル, 生成物 and back to チャット | The open conversation is still there |
| NAV-038 | A page other than the chat (history, models, 生成物, settings) | The header and the menu bar stay, so チャット is one tap away |
| NAV-039 | A switch that is on | The dark green gradient with the pale knob, 52 × 30 |
| NAV-040 | The window is resized from phone to wide | The page and the open conversation stay; the sidebar appears |
| NAV-041 | A button that cannot be used now (no action) | It is drawn faded (45 %) and a tap does nothing |

## UPD — updates

The update card is in 設定 → アップデート; the banner is above every page. Tests use a fake GitHub; the running version is 0.4.0.

| ID | Case | Expected |
|---|---|---|
| UPD-001 | Opening the update settings | 「現在のバージョン  v0.4.0」, the button 「更新を確認」 and 「GitHub のリリースから新しい版を探します。」 |
| UPD-002 | Tapping 「更新を確認」 | A spinner with 「確認しています…」; 「更新を確認」 is hidden until the check ends (no second check) |
| UPD-003 | The check finds the version that runs | 「最新の版です」 with a green check; no banner |
| UPD-004 | The check finds a newer version | 「新しい版」 and its tag, the release notes in a box that scrolls, 「ダウンロードして更新」 and 「リリースページ」; 「更新を確認」 is back |
| UPD-005 | A newer version with empty notes | No empty notes box |
| UPD-006 | The check fails (e.g. HTTP 404 of a private repository) | The reason in red (for 404: a token with Contents: read is needed); no banner |
| UPD-007 | 「ダウンロードして更新」 while the file comes | 「(tag) をダウンロード中…」, a progress bar and 「x MB / y MB」; 「更新を確認」 is hidden |
| UPD-008 | The download is complete and its SHA-256 matches | 「(tag) をダウンロードしました（SHA-256 確認済み）」, 「インストールするとアプリが再起動します。」, 「今すぐインストール」 and 「後で」 |
| UPD-009 | Tapping 「後で」 | The card goes back to its first state and the banner goes |
| UPD-010 | A newer version was found (also by the automatic check) | A banner 「AInum (tag) があります。タップして内容を確認」 under the header, on every page |
| UPD-011 | Tapping the banner | The update settings open, showing the version found |
| UPD-012 | Tapping × on the banner | The banner closes; the settings do not open |
| UPD-013 | The new version is downloaded and waits to be installed | The banner stays until it is installed or put off |
| UPD-014 | Nothing new (or no check yet) | No banner |
| UPD-015 | The version line in the drawer, the sidebar and the settings sheet | 「AInum v0.4.0」; 「AInum v—」 while the version is not known |
| UPD-016 | The automatic (silent) check fails | Nothing is shown; the card stays as it was |
| UPD-017 | A downloaded file does not match its SHA-256 | It is deleted and the card says why |
| UPD-018 | The browser version | The update section is only a note with the version (the browser always loads the newest) |
| UPD-019 | The connection drops or stalls during the download | The part already received is kept and the download continues from there (Range), checked by the whole file's SHA-256; a server that ignores Range or a broken part file is fetched again from the start |
| UPD-020 | The connection keeps dropping | After the set number of tries the download stops with a reason |
| UPD-021 | A release with a difference file for the installed build (Android) | Only the difference is downloaded and the new app is built from it; a wrong base, no difference or the setting off downloads the whole file |
| UPD-022 | After the update is installed | The download of the version now running is deleted |
| UPD-023 | Releases of several platforms in the repository | Only this platform's newest release is offered; its file is found by its ending (old and new product names) |
| UPD-024 | A large update file | It is fetched over several connections and is the same file in the end |

## ART — artifacts and pages

The 生成物 page lists the finished code blocks of the conversation on the screen; the embedded page view shows an HTML/SVG block or a page inside the chat.

| ID | Case | Expected |
|---|---|---|
| ART-001 | Opening 生成物 | Heading 「生成物」 and 「会話の中で作られたコードやHTMLをまとめて確認できます。」 |
| ART-002 | No finished code yet | A sample card 「生成物のサンプル」 (「UIプレビュー · HTML」, label 「サンプル」, 「プレビュー」 and 「コピー」, no 「保存」) and the note 「生成物はここに保存されます」 |
| ART-003 | Replies with several code blocks | One card per finished block, the newest (last) first |
| ART-004 | The title of a card | An HTML page's <title>, else its <h1> (tags removed), else 「HTML ページ」; other code 「language · first line」 (first line up to 40 characters), 「コード · …」 without a language |
| ART-005 | The line under the title | 「index.html · html」 for HTML, 「main.py · python」 etc.; an unknown language keeps its name as the extension; no language is 「main.txt · text」 |
| ART-006 | A block longer than 7 lines | The card shows the first 7 lines and then 「…」 |
| ART-007 | Code in the user's own message, or a block still being written | Not listed |
| ART-008 | Tapping 「コピー」 on a card | The whole code is on the clipboard and 「コピーしました」 is shown |
| ART-009 | Tapping 「プレビュー」 (HTML cards only) | The page opens in the system browser from an address on this device (http://127.0.0.1/…) |
| ART-010 | Tapping 「保存」 | A save dialog is offered with the card's file name and the code; after saving 「保存しました」; cancelling says nothing |
| ART-011 | Another conversation is opened, or a new one started | The page lists that conversation's code; an empty one shows the sample again |
| ART-012 | A very long title on a small phone (320 wide) | The title stays on one line with …; nothing overflows |
| ART-013 | 「表示」 on an HTML block in a reply | The page is shown inside the chat at the set height (360 by default); 「閉じる」 removes it; nothing is drawn until asked |
| ART-014 | The address of a page shown inside the app | Served by the app on 127.0.0.1 at an address no other app can guess, sandboxed (no same-origin access) |
| ART-015 | The setting 「HTML・SVG の高さ」 | The page takes that height; 0 removes 「表示」 (「ブラウザ」 stays) |
| ART-016 | An SVG block | 「表示」 shows it in a plain page; other languages have no 「表示」 |
| ART-017 | The page cannot be shown inside the app (no WebView) | The card, at least the page's height, says 「このアプリの中では表示できませんでした（reason）」 and 「ブラウザで開く」 opens the address in the browser |
| ART-018 | A page the tool show wrote into a reply | A card with the page's title and buttons, not the JSON and no copy button; it shows the page that was written |
| ART-019 | A page of a port or of a workspace folder | The card names 127.0.0.1:port/path or /workspace/folder; a workspace page is served from its folder (its files load) |
| ART-020 | A workspace page that does not exist | Nothing is drawn and a toast says 「ワークスペースに、そのページがありません」 |
| ART-021 | A page block that asks for something not allowed (port 22) | It stays plain code, without 「表示」 |
| ART-022 | The setting to show pages by themselves | Off by default; when on, a new page opens once by itself, and after 「閉じる」 it does not come back by itself |
| ART-023 | The page cannot be shown, at the smallest offered height (240) | The notice and 「ブラウザで開く」 still fit inside the card and the button works |

## MODEL — models and providers

The モデル管理 page (device models), the モデル設定 page (使うモデル, the providers, one provider's page, オンライン共通 and its 詳細), the provider editor, the model picker 「モデルを選ぶ」, the model editor, and what happens when the model in use goes. Tests: `test/cases/model_cases_test.dart` and the files named in the map.

| ID | Case | Expected |
|---|---|---|
| MODEL-001 | モデル管理 on an OS where the local engine does not run (anything but Android) | The page is titled 「モデル管理」 and says 「このOSでは、モデルを読み込めません」 (download, import, check and delete still work); the add button reads 「基本モデルをダウンロード（<name>・約<size>）」 |
| MODEL-002 | モデル管理 with no local model loaded | 「現在の実行状態」 reads 「ローカルモデル未導入 · デモ応答のみ」 with the label 「未接続」; no 「モデルを解放」 |
| MODEL-003 | A local model is loaded; then 「モデルを解放」 is tapped | The state shows 「<name> · <engine>」 and 「接続済み」, its card says 「使用中」, no add button; after 「モデルを解放」 the state is 「未接続」 again |
| MODEL-004 | A model is being read into memory | A spinner and the text of what is read (「<file> を読み込み中…」); the add button is hidden until it ends |
| MODEL-005 | Reading a model failed | The reason is shown in red under 「現在の実行状態」, and the add button is back |
| MODEL-006 | A model needs more memory than is free | A card 「メモリが足りない可能性があります」 names the file, the estimated use and the free memory, says the settings are not changed by themselves, and offers 「キャンセル」 (removes the card) and 「このまま読み込む」 |
| MODEL-007 | The Hugging Face ranking is read: size chips, a repository card, its other files | One list per size chip (〜1B, 1〜5B, …) from the trusted publishers, each card with publisher, downloads and size; the file that fits is chosen by itself (never BF16), 「ほかのファイル」 lists the others and a tap chooses one; the ranking is kept for the next start |
| MODEL-008 | The ranking cannot be read (offline) or was never read | The note says why (「Hugging Face から一覧を取れませんでした…」) and 「まだ一覧がありません…」, and the built-in models are listed directly (not folded) |
| MODEL-009 | A size has more than ten models | Ten are shown with 「もっと見る（あと N 件）」, which adds ten at a time until none are left; another size chip starts at ten again |
| MODEL-010 | 「一覧を取り直す」 (the round arrow next to the list's title) | The Hub is read again (one listing per size), and the note then says when it was read and 「公式と主要な量子化元のみ（設定で変更）」 |
| MODEL-011 | A repository card whose files are not read yet; one with no GGUF file | 「ファイルを調べています…」; 「このリポジトリには使える GGUF がありません」 |
| MODEL-012 | A model not downloaded; then downloading | 「ダウンロード」; while it downloads, a progress bar, 「<done> GB / <total> GB」 and 「一時停止」 |
| MODEL-013 | A download paused (with a reason), being checked, or failed | Paused: 「再開」 and 「破棄」, the reason in red; checking: a spinner and 「確認中」; failed: the reason in red and 「再試行」 |
| MODEL-014 | A downloaded model that is not in use | 「読み込み」 on Android, 「Android のみ」 (off) elsewhere, with 「整合性」 and 「削除」 |
| MODEL-015 | A model file in the folder that is neither built in nor in the ranking | Its own card with the file name and 「取り込み済みのファイル」, 「読み込み」 / 「Android のみ」 and 「削除」 |
| MODEL-016 | 「ファイルから追加（.gguf / .litertlm）」 with another kind of file, or cancelled | Another kind: toast 「.gguf または .litertlm のファイルを選んでください」 and nothing is imported; cancelled: nothing happens |
| MODEL-017 | Any model card, then the context length is changed | The card gives the file size and 「推定RAM <size>（ctx <length>）」, which follows the context length at once |
| MODEL-018 | モデル設定 on a wide window, then on a phone; the page's back button | Wide: the list and the chosen item side by side; phone: the item replaces the list, with one back button (not two) that returns to the list first, then to the settings pages |
| MODEL-019 | モデル設定 on a wide window with nothing chosen | The right side shows 「ローカル（この端末）」; in the browser version there is no ローカル tile and the right side shows 「オンライン共通」 |
| MODEL-020 | Phone, a provider open, the system back (Android back gesture) | The list of モデル設定 comes back first; a second back leaves for the settings pages |
| MODEL-021 | 「会話のモデル」 in 「使うモデル」 | Shows 「<provider> · <model>」 that answers (or the device model's name) and opens 「モデルを選ぶ」 |
| MODEL-022 | 「plan は会話と同じ」 on, then off | On (the default): no 「plan のモデル」 row; off: 「plan のモデル」 appears and the setting is saved |
| MODEL-023 | The provider list | Each tile shows the name (the id when it has none), 「N 件のモデル」 or 「モデル未追加」 (never a model's name), and 「使用中」 only on the provider that answers |
| MODEL-024 | The dot of a provider tile | Amber with no key or no models, grey with both, green after a connection test that worked, red after one that failed |
| MODEL-025 | 「有効」 of a provider switched off, then on | Off: its tile says 「オフ」 and 「モデルを選ぶ」 has no folder for it; on: both come back |
| MODEL-026 | A provider someone shares with this device | Its tile carries 「共有」; an own provider does not |
| MODEL-027 | The 「ローカル（この端末）」 tile | 「未読み込み」, or the loaded model's name; 「使用中」 while the device model answers |
| MODEL-028 | The browser version with no provider | The list has 「プロバイダなし」 「下の「プロバイダを追加」から登録します」; 「モデルを選ぶ」 has no device model and says 「一致するモデルがありません」 |
| MODEL-029 | 「全モデルを読み込む」 | Off with no provider; otherwise every list is read and a toast says 「N 件のプロバイダから、合計 M 件のモデルを読み込みました」 and 「読めなかったもの：<name>（reason）」; the counts in the list follow |
| MODEL-030 | 「使えるか確かめる」 | Checks only the models that are set up (no question first), says the result model by model, and marks them; off when every provider is shared |
| MODEL-031 | 「オンライン共通」 | Opens temperature, top_p, 最大トークン, 応答の待ち時間 (a typed value is saved); its 詳細 has 共通の最大トークン, the lookup switches, モデル一覧, 最近使った, 使えるか, 切り替え, 送る前のチェック |
| MODEL-032 | The device model's page, 「答えに使う」 → 「使う」 | The device model answers, toast 「ローカルモデルで答えます」, and the row shows 「使用中」 instead of the button |
| MODEL-033 | The device model's page, 「モデルファイル」 → 「管理」 | Opens モデル管理 |
| MODEL-034 | The device model's page: its settings | The rarely changed ones (top_k, min_p, KV キャッシュ, …) are behind 詳細; the cache file rows appear once 「キャッシュ保存」 is on; a local value never changes the online one |
| MODEL-035 | A provider's 「有効」 switch, also on the provider in use | Saved at once; the provider in use is not switched off and the page says 「使用中のプロバイダは切れません。先に別のモデルを選んでください」 |
| MODEL-036 | A provider's 「Base URL」: typed, then Enter (or leaving the field) | Saved only then; an http:// address shows the warning that the key would be readable on the way |
| MODEL-037 | A provider's 「APIキー」 | 「保存」 is off while the field is empty; a saved key is never shown again, the field empties, 「キーを保存しました」, and the hint reads 「保存済み（末尾 XXXX）」 |
| MODEL-038 | 「接続テスト」 → 「テスト」 that works | 「つながりました · <ms> ms · N 件のモデル」 in green; the key is not shown |
| MODEL-039 | 「テスト」 with no Base URL | 「Base URL（https://…）を入れてください」, nothing is sent, the dot turns red |
| MODEL-040 | 「テスト」 that the server refuses | 401: 「401: キーが受け付けられません。キーを確かめてください」; 404: 「404: Base URL の末尾を /v1 にしてみてください」; 429: 「429: 回数制限です。少し待ってからやり直してください」 |
| MODEL-041 | 「一覧を取得」 | The list is read, the page says 「N 件のモデルを読み込みました（新しく N 件）」, the models are listed and both counts (「N 件」, the tile's 「N 件のモデル」) follow |
| MODEL-042 | A provider with no models | 「0 件」 and 「モデルがまだありません。「一覧を取得」で提供元の一覧を読むか、「追加」で名前を入れてください。」 |
| MODEL-043 | 「追加」 → a model name → 追加; a name already there; やめる or an empty name | Added and set up, 「<name> を追加しました」; 「そのモデルはすでにあります」 and nothing added; nothing added |
| MODEL-044 | A provider with more than eight models: the search, 「オンのみ」 | The search field narrows the list as typed; 「オンのみ」 leaves out the models switched off |
| MODEL-045 | A provider with more than thirty models | Thirty at a time with 「さらに表示」; 「すべてオフ」 / 「すべてオン」 switch every model of this provider and no other provider's |
| MODEL-046 | A model's switch 「一覧に出す」 turned off | Saved; the name turns faint, its 「使う」 is off, it is left out of 「モデルを選ぶ」; the model in use stays in the picker even when switched off |
| MODEL-047 | 「使う」 on a model, or a tap on its name | It answers from then on, toast 「<provider> · <model> で答えます」, the row and the tile show 「使用中」 |
| MODEL-048 | The labels of a model in a provider's list | Context (「131k」, 「1M」), 「ツール」, 「画像」, 「思考」 as known, 「設定済み」 for a model set up; 「使えません」 (red) for one this key cannot use |
| MODEL-049 | The pencil 「<model> を編集」 | Opens the model editor for that model (its id, 表示名, 画像を送る, …) |
| MODEL-050 | 詳細 → 「名前」 typed, then Enter | Saved; an empty name is not saved (the old one stays) |
| MODEL-051 | 詳細 → 「ツール呼び出し」, 「一覧の自動取得」, 「キャッシュの印」, 「通信方式」, 「接続を編集」 | Each switch is saved to the provider; 通信方式 reads 「Chat Completions」 or 「Responses（/responses）」; 「接続を編集」 opens 「プロバイダを編集」 |
| MODEL-052 | 詳細 → 「このプロバイダを削除」 → 「削除」 | A dialog 「このプロバイダと、保存したAPIキーを削除します。」; やめる keeps it; 削除 removes it and its key, toast 「削除しました」, and the list is shown |
| MODEL-053 | Deleting the provider that answers | The device model answers from then on (its tile shows 「使用中」) |
| MODEL-054 | 「プロバイダを追加」, then 保存 with no Base URL | A sheet titled 「プロバイダを追加」 with the kinds OpenAI 互換 (chosen), Cloudflare AI Gateway, JSON; 保存 says 「Base URL（https://…）を入れてください」, saves nothing and stays open |
| MODEL-055 | 「プロバイダを追加」 with a Base URL and a key, no name, 保存 | Saved with the name 「プロバイダ」 and its key, the sheet closes, toast 「プロバイダ を保存しました」, a tile appears |
| MODEL-056 | 「接続を確認」 with no Base URL; with JSON chosen | 「Base URL（https://…）を入れてください」; with JSON the button is off |
| MODEL-057 | 「通信方式」 in the editor of a provider, 保存 | 「Responses (/responses)」 shows the switch 「バックグラウンド処理（background: true）」, 「Chat Completions」 hides it and turns it off; saved with the provider's models kept, toast 「<name> を保存しました」 |
| MODEL-058 | Cloudflare AI Gateway in the editor | No Base URL field and no list switch; an account ID that is not one is refused and nothing saved; the address is made from the account ID, the gateway ID goes in a header (「default」 when empty), the first model and the token are saved; opened again it shows the same fields |
| MODEL-059 | JSON that cannot be read, 保存 | The reason (「JSON として読めません…」) in amber; nothing is saved and the sheet stays |
| MODEL-060 | The editor of a provider, JSON → 「JSON をコピー（キーは含みません）」 | The field holds the provider as JSON; the copy has no key; 「コピーしました」 |
| MODEL-061 | Several providers pasted as JSON | All are added (with keys from apiKey or an Authorization header, kept in secure storage), and their lists can be read at once |
| MODEL-062 | 「プロンプトのキャッシュ用の印を送る」 in the editor | Off at first; on, it shows 「キャッシュの項目名」 (prompt_cache_key); both are saved and shown again; a field name that cannot be used is refused with the reason |
| MODEL-063 | 「モデルを選ぶ」, a model chosen | A note, a search field, 「ローカルモデル（この端末）」 first, a folder per provider; the chosen model answers, toast 「<provider> · <model> で答えます」; in the chat the same picker is 「この会話のモデル」 and 「アプリのモデルに従う」 |
| MODEL-064 | 「モデルを選ぶ」 → the device model with none loaded | The device model becomes the one in use and モデル管理 opens |
| MODEL-065 | A search in 「モデルを選ぶ」; one that finds nothing; ✕ 「消す」 | Every folder opens while searching; 「一致するモデルがありません」; 消す empties the field and the folders are back |
| MODEL-066 | 「モデルを選ぶ」 opened | The folder of the model in use is open with a filled mark on that model (only one), the others closed; a tap on a folder opens or closes it |
| MODEL-067 | A model in 「モデルを選ぶ」 | Its line says what is known: 「設定済み · 文脈 128K · 画像 · 思考」; a model only in the list has no 「設定済み」 |
| MODEL-068 | A model this key cannot use / one checked usable, in a model list | Greyed with 「使えません：<reason>」 and a mark, last in its folder; a usable one has a green mark and 「使えると確認済み」; a greyed model can still be picked |
| MODEL-069 | Models used before | 「最近使った」 is the first folder, open, with 「<provider> · <model>」 |
| MODEL-070 | 「モデルを選ぶ」 closed without a choice | Nothing changes and nothing is said |
| MODEL-071 | 「使えないものを隠す」 on | The models known to be unusable leave the lists; the model in use stays |
| MODEL-072 | The model editor: limits, the maker's note, the thinking and tool settings | The maker's recommendation is shown; 「推定した送り方を入れる」 fills the thinking format; context, max output, tool style and reasoning replay are saved |
| MODEL-073 | The model editor's 「画像を送る」 | Starts from the user's choice, else this provider's list, else another provider's list of the same family, else the name; the choice is saved |
| MODEL-074 | The model editor: 表示名 empty, temperature 5, top_p 3, a prompt, 保存 | The name becomes the id, temperature is saved as 2 and top_p as 1, the prompt is saved, the sheet closes, toast 「<model> を保存しました」 |
| MODEL-075 | 「処理の種類（service_tier）」 | 「指定しない」 at first; 「flex」 chosen is saved |
| MODEL-076 | 「公式の推奨を入れる」 | Only for a model whose maker recommends values; fills the fields and says 「推奨の値を入れました。保存すると反映されます」, nothing saved before 保存 |
| MODEL-077 | オンライン共通 → 詳細 → モデル一覧 | Each provider: 「N 件 · 取得 <age> · 設定済み M 件」 (未取得, たった今, 3 時間前, …); 「今すぐ」 reads it and says the result; its switch 「<name> の一覧を自動で取得」 is saved |
| MODEL-078 | Sending to a model whose image support is not set | The chat sends images when another provider's list says the same family takes them, without saving anything to the model |
| MODEL-079 | 詳細 → 最近使った | Lists 「· <provider> · <model>」; 「履歴を消す」 forgets them all |
| MODEL-080 | 詳細 → 使えるか | Its switches and numbers are there and saved (any number can be typed); 「印をすべて消す」 shows the count and forgets every mark |
| MODEL-081 | 詳細 → 切り替え → 「ルールを追加」 | 保存 waits until a model and at least one replacement are chosen; the rule is listed as the model, 「1. <provider> · <model>」… and 「切り替える失敗: 既定」 |
| MODEL-082 | A fallback rule: replacements reordered, a failure chosen, edited, deleted | 上へ / 下へ change the order that is saved; with 429 chosen the list says 「切り替える失敗: 429 と 5xx・接続の失敗」; an edit replaces the rule; 削除 removes it |
| MODEL-083 | 詳細 → 送る前のチェック | 「文脈の長さが未設定です」 or 「文脈: N トークン」 for the model in use; 「調べる」 with no MCP server says 「有効な MCP サーバーがありません」 |
| MODEL-084 | The model in use leaves its provider's list | Nothing else is chosen in its place (also after a restart); toast 「使っていたモデル（<model>）がなくなりました。モデルを選び直してください」; the model reads 「モデル未設定」 |
| MODEL-085 | A model only in a provider's list is chosen; a model in neither list | It is set up with what the list says and answers; one in neither cannot be chosen |
| MODEL-086 | A model chosen with 「選んだときに確かめる」 on | That one model is asked once (not at start, not when a fresh result is known) and the user is told when this key cannot use it |
| MODEL-087 | The page of a shared provider | No APIキー row, the address cannot be edited, 「オーナー」, 「残りの予算」 and 「期限」 from what the sharing page knows (「まだ分かりません」 when unknown); 「テスト」 and 「一覧を取得」 are off and nothing is sent |
| MODEL-088 | The editor of a shared provider | No key field, the address is read-only, no 「接続を確認」, and 保存 keeps the owner's token |
| MODEL-089 | モデル設定 (the list and a provider with 詳細 open) at every phone and wide size, text scale and theme | Nothing overflows and nothing throws |
| MODEL-090 | The rows of モデル設定, ローカル and オンライン共通 | Titles and notes keep the length rules of every settings page, and no page has too many rows with 詳細 closed |
| MODEL-091 | Checking a model against the key's own model list | A model not in the key's list, or one that does no chat, is marked without any chat request; choosing such a model says so at once |
| MODEL-092 | A reply says 「このキー（プラン）では使えない」 | That model is marked and the message says which model and what to do (another model is not marked, an answer takes the mark back); with 「送信で分かったら印」 off nothing is marked but the message still says it |

## SET — settings

The settings screen: the list of the seven pages, the search over every row, the page header, the rows (switches, numbers with 目安 chips, choices, text), the 詳細 folds, the reset of a changed row, and every page but the models page (its own area). Tests run on a PC, so the commands group is the PC one; the Android Linux environment rows are not in this list.

| ID | Case | Expected |
|---|---|---|
| SET-001 | Open 設定 with no page chosen | The heading 「設定」, the search field and the seven pages as one column of rows in order (icon, name, a line about what is in it), each at least 48 tall; no page is open and there is no back button |
| SET-002 | The list of pages at 360 and 411 wide, at text size 100 % and 130 %, and wide | Every row is at least 48 tall and nothing sticks out of the window |
| SET-003 | Tap a page row in the list | The page's own screen opens with only that page's rows (e.g. 「表示と通知」 shows 「テーマ」 and 「思考の表示」, not 「口調」) and the list is gone |
| SET-004 | Tap the back button in a page's header | The list of pages comes back |
| SET-005 | Press the system back on a page | The list comes back and the app stays on 設定; on the list, back is the app's own |
| SET-006 | Leave 設定 while a page is open, then come back | The list is shown, not the page that was last open |
| SET-007 | Scroll the list down and open a page | The page starts at its top; nothing scrolls by itself |
| SET-008 | Another part of the app opens a settings group (sidebar, banner, 分担 button), also while another page is open | That page opens directly, at that group; the request is used up |
| SET-009 | A page is open | Its header has the back button (「設定の一覧へ戻る」) and the page name beside it |
| SET-010 | Phone: tap 設定 in the menu bar | A sheet opens over the chat with 「設定」, 「閉じる」, the dark-mode row, the seven pages (name and line, same order as the list) and the version; 「閉じる」 closes it; a row closes it and opens that page |
| SET-011 | Wide window: tap 設定 | The settings screen opens directly (no sheet); チャット goes back |
| SET-012 | Phone: the dark-mode switch in the settings sheet | The theme changes |
| SET-013 | Open a page, then go back to the list | The app is told which page is shown (the sidebar marks it), and that none is once back on the list |
| SET-014 | Type a word in the settings search | The results take the place of the list (or of the page), each with where it is and its title |
| SET-015 | Type a word that matches nothing | 「見つかりませんでした。別のことばで試してください（「トークン」「通知」「上限」など）。」 |
| SET-016 | Type in full-width letters or in hiragana (「ｔｉｍｅｏｕｔ」, 「とーくん」) | The same rows are found as with the plain word |
| SET-017 | Look at a result | It says its page and group as 「page › group」 (a group that is the page says it once) |
| SET-018 | Tap a result | Its page opens and the search field is emptied |
| SET-019 | Tap a result whose row is inside a closed 詳細 | The 詳細 opens and the row is there |
| SET-020 | Tap a result whose row is far down its page | The page scrolls so the row is on the screen, and the row lights up for a moment |
| SET-021 | Tap a result that is a page (e.g. 「上級設定」) | The page opens at its top |
| SET-022 | The clear button of the search field | It is there only when something is typed; 「検索をやめる」 empties the field and brings the list back |
| SET-023 | Search while a page is open, then clear the search | The results replace the page; clearing shows the same page again |
| SET-024 | Press "/" while no text box has the focus; press "/" inside a text box | The first puts the cursor in the search field; the second types a "/" in that box |
| SET-025 | Press Ctrl+K or Cmd+K | The cursor goes to the search field and what is already typed there is selected |
| SET-026 | Press "/" while a dialog is in front of the settings | Nothing happens to the search field |
| SET-027 | Search for the name of a page | That page is the first result |
| SET-028 | Search for two words (「mcp タイムアウト」) | Only rows that match both are found |
| SET-029 | Search for 「通知」 | The 表示と通知 page first, then its four notification settings |
| SET-030 | Change a row from its default | A dot is shown before its title and a 「既定に戻す」 button beside it; the button puts the default back and the dot goes |
| SET-031 | A row at its default | No dot and no reset button |
| SET-032 | Tap the (i) of a row | Its long explanation opens (口調: 「回答の話し方です（200文字まで）…」) |
| SET-033 | A group with 詳細 | The rows inside are hidden at first; a tap opens them, another tap closes them |
| SET-034 | Open a 詳細, leave the page and open it again | The 詳細 is still open (for as long as the app runs) |
| SET-035 | Type a number between the guide values into a number field | It is saved as typed |
| SET-036 | Type a number outside the guide values | It is kept, and the guide line adds 「（いまは目安の外）」 in amber |
| SET-037 | Type a number below the smallest allowed value, or above the largest | It is corrected to that limit (0 or 1 at the bottom; e.g. 300 % for the text size) |
| SET-038 | Type letters into a number field, or empty it | The saved value does not change |
| SET-039 | Tap a 目安 chip under a number | Its value is put in and saved; the chip of the value in use is lit, and none is lit for a value that is not a chip |
| SET-040 | The guide line under a number | It names the range of the guide values and what 0 means (「目安 300〜3000・0 は制限なし」) |
| SET-041 | A number field that is empty | Its hint shows the app's own value |
| SET-042 | Reset a number after typing into it | The field shows the value put back |
| SET-043 | A value kept as a fraction (速度⇔精度, 文字の大きさ) | It is typed and shown as a whole percent, and saved as a fraction |
| SET-044 | Pick an item in a choice row | It is saved and the row is marked as changed |
| SET-045 | Tap a switch row | The value flips and is saved |
| SET-046 | Type into a text row | It is saved as it is typed |
| SET-047 | A large text size | The control of a row goes under its text, whole and at the right; one wider than the row shrinks to fit |
| SET-048 | Every page with its 詳細 closed and opened | Titles are at most 12 characters, notes one line of at most 28, at most 25 rows with 詳細 closed |
| SET-049 | 口調 | The empty box shows 「例: 丁寧で簡潔に」; typed text is saved at once |
| SET-050 | 速度⇔精度 | A percent field (no slider) with chips 0/30/42/70/95; 42 is saved as .42, 150 becomes 100 % |
| SET-051 | エージェント | 「自動」 and every agent are offered; a choice is saved; 「自動」 is saved as no choice |
| SET-052 | AI が役割を選ぶ | A switch that is saved |
| SET-053 | 返信の最大文字数 | Chips with 「制限なし」 for 0 (the default, lit); a chip or a typed value is saved |
| SET-054 | 詳細 「ツール呼び出しの上限」 | ツールの回数上限 has a chip 「なし」 for 0; 繰り返しで止める keeps a typed value between 2 and 10 (more is 10, less or empty is 2) |
| SET-055 | タイトル | 「タイトルを考える」 is a switch; 「タイトルの長さ」 is typed in 文字, with chips |
| SET-056 | 「タイトルを考える」 off, or a device model | No title is asked of the model; the first question stays the title |
| SET-057 | 分担モード | The switches 「分担モード」 and 「先に調べる」 are saved; 「モデル設定へ」 opens the models page |
| SET-058 | 分担モード 詳細 「数と長さの上限」 | レビューの回数 has chips; inside the 詳細 are タスクの最大数, 同時に走らせる数, 分担数の上限, plan が読む長さ, coding の長さ (0 is 「自動」) |
| SET-059 | PC: コマンド実行 with the sandbox on, then off | On: 「コンテナの中で動かす」 and the container in the 詳細. Off: 「実行前の確認」 (自動 「危険な操作だけ止める」) and 「危険な操作の一覧」 |
| SET-060 | PC without the sandbox, 自動: edit 「危険な操作の一覧」 | Each line is saved as a pattern; lines that are not a valid pattern are counted (「読めない行が 1 つあります」); 「一覧を既定に戻す」 puts the default list back in the box |
| SET-061 | PC without the sandbox: 実行前の確認 | 毎回確認 / 確認しない are saved and said under the title; the dangerous list shows only with 自動; 「コマンドを渡す先」 is there |
| SET-062 | PC with the sandbox: the 詳細 of コマンド実行 | 待ち時間の上限, 出力の上限, コンテナのソフト (saved), コンテナの通信 (saved), イメージ, コンテナの名前, and the コンテナ row with 「確かめる」 and 「作り直す」 |
| SET-063 | コマンド実行, 毎回確認する, 外部の後は確認, コマンドの待ち時間 | The switches are saved; the wait is typed in 秒 with chips |
| SET-064 | MCP with no server | 「まだサーバーがありません」 |
| SET-065 | 「MCP サーバーを追加」 and a preset chip (「GitHub を入れる」) | The editor opens; the chip fills the name and the address and says what the token is |
| SET-066 | Save a server whose address is not http(s) | 「URL は http(s) で入れてください」; nothing is saved |
| SET-067 | Save a server | It is listed with its name, its address, 有効/無効 and 「トークン未設定」 when it has no token; 「… を保存しました」 |
| SET-068 | An http:// address (not on the home network) for a token | A warning that the token would go in the clear; https, the home network and an empty field get none |
| SET-069 | 「編集」 on a server | 「MCP サーバーを編集」 with its fields filled and no presets; saving keeps its id |
| SET-070 | The delete button of a server | It asks first; 「やめる」 keeps it; 「削除」 removes it, its token and the secrets that read its token, and says 「削除しました」 |
| SET-071 | 「接続を確かめる」 in the editor of a new server | 「保存してから確認してください」 |
| SET-072 | 探して呼ぶ and 切り替える大きさ | The switch is saved; the info says it covers the MCP tools and the less-used built-in tools; 切り替える大きさ has chips, 「常に」 for 0 |
| SET-073 | Tools that were allowed with 「次から確認しない」 | 「確認しない道具」 lists them (server · tool); 「外す（また確認する）」 takes one out; nothing is listed when there are none |
| SET-074 | ページと端末 | ページを表示する and スマホを操作する are switches; in the 詳細, ページを自動で開く is a switch and 「adb プログラム」 is saved trimmed (empty is 「adb」) |
| SET-075 | The 検索 page | 共通 (件数, 待ち), 使う順番, ローカル (SearXNG, ほかのサーバー, サーバーを追加), オンライン API (検索 API を追加), キー不要 (DuckDuckGo); a local API is with the local ones, an online one with the online ones |
| SET-076 | 使う順番: 上へ / 下へ | A source moves one place and the order is saved; the first cannot go up and the last cannot go down |
| SET-077 | No source at all | 「使える検索先がありません。下で SearXNG のアドレスか検索 API を入れてください。」 |
| SET-078 | A list of APIs with nothing in it; 「検索 API を追加」 | 「まだありません」; the editor offers the templates, and a template fills its fields |
| SET-079 | Save an API that cannot work (no {query} in the address) | The reason is said; nothing is saved |
| SET-080 | Save an API | Listed with its name, its address without the query, 「有効」, and 「API キー未設定」 when it needs a key; 「… を保存しました」; the key is not in the settings file |
| SET-081 | Save an API whose headers are not JSON | The problem is said; nothing is saved |
| SET-082 | Choose POST in the editor, then GET | 「本文（JSON）」 appears for POST and goes for GET |
| SET-083 | The delete button of an API | It asks first; 「やめる」 keeps it; 「削除」 removes it and its key and says 「削除しました」 |
| SET-084 | 「サーバーを追加」 under ローカル | The editor starts from the SearXNG template; the saved server is listed with the local ones |
| SET-085 | Turn DuckDuckGo off | It is saved and leaves 使う順番 |
| SET-086 | 検索結果の件数, 検索・天気の待ち, SearXNG アドレス | Typed or chip values are saved |
| SET-087 | テーマ | Every theme is offered; a choice is saved and the page changes at once |
| SET-088 | 明るさ | 端末に合わせる / ライト / ダーク are saved and the page follows |
| SET-089 | 文字の大きさ | A percent typed from 50 to 300 (more is 300), with chips; it applies to the whole screen and is read back after a restart |
| SET-090 | 思考の表示, 思考を開いておく | Switches that are saved |
| SET-091 | Tap a tile of the thinking icons | That style is chosen and saved, the tile is lit, 「思考中のアイコンを変更しました」, and the dropdown above follows; the dropdown chooses too |
| SET-092 | The names under the thinking icons at a large text size | Each stays on one line in its tile |
| SET-093 | コードを折りたたむ, HTML・SVG の高さ | Chips say 「なし」 for 0, 「40 行」, 「480 px」; a chip is saved |
| SET-094 | Turn a notification setting on where notifications are not allowed | The app asks for the permission; when refused it says 「通知が許可されていません。端末の設定でこのアプリの通知をオンにしてください」; turning one off, or 見ていないときだけ, asks nothing |
| SET-095 | The notification settings while replies finish | 返信が終わったら off gives none; 見ていないときだけ off notifies the chat in front too |
| SET-096 | データと秘密 → 保存 | 「端末内保存」 says 「有効」 |
| SET-097 | エラー報告 without a token | 「エラーの自動送信」 says 「送れません」 and its (i) says why (「トークンが未設定です」); the test button waits; with a token it says 「送れる状態です」 |
| SET-098 | The issue token | Typed hidden, kept in the secure storage only (not in the settings file) |
| SET-099 | 「送る」 of テスト送信 | It says the token was refused (「断られました。トークンの権限…」) or 「つながりました（issue #N）。送り先に、テストの issue ができています」 |
| SET-100 | The 詳細 of エラー報告 | コメントの間隔 and 1 時間の件数上限 (saved), the newest reports with their status, and 「送る内容の例（いちばん新しい報告）」 |
| SET-101 | 送り先リポジトリ | Saved without spaces; a name that is not owner/name makes the reports 「送れません」 |
| SET-102 | 上級設定 → アップデート | 自動で確認する, 自動で更新する and 確認の間隔 are saved; the 詳細 has 差分だけ取る, リポジトリ (saved trimmed) and a hidden GitHub トークン |
| SET-103 | 上級設定 → 上限と待ち時間 | Five groups (添付, ページ, 通信, 長い会話の要約, ダウンロード), each closed until opened, each with its rows; values are saved |
| SET-104 | 上級設定 → 情報 | 「バージョン」 shows the running version (v0.4.0 in tests) |
| SET-105 | The app's chats run on the command line (PC, Android): 思考の量, 口調, 分担 and its models, 検索 and its count, temperature / top_p / 最大トークン, 会話の要約, 送る前のチェック, 上限と待ち時間, スマホ操作, API を呼ぶ settings, モデルに使わせない秘密 | They show the command line's own keys of `settings.toml` (its default when the file says nothing), and a change is written there (e.g. `search.enabled`, `effort`, `coding.developers`), not in the app's table `gui` |
| SET-106 | The first start after the update, with values the user had changed in the app | A changed value the file says nothing of moves into the command line's key; a key the file has wins; nothing moves twice |
| SET-107 | A shared setting is changed in the file (by the terminal or by hand) | The app reads it, and its next write does not undo it |
| SET-108 | The chats run on the command line (PC, Android): コマンド → ルール（許可・確認・拒否） | The rules are the command line's `[permissions] allow / ask / deny` (the terminal reads the same); a saved change is written there with the rest of the file kept; 毎回確認する follows a `run_command` rule in 許可 |
| SET-109 | Edit the rules and press 保存 | One rule to a line (empty lines and spaces dropped); a line that is not `tool` or `tool(pattern)` is refused with 「「…」はルールとして読めません」 and nothing is saved; 「ルールを保存しました」 once written, the error otherwise |
| SET-110 | The rules sheet with a conversation on the command line open | It lists what 「この会話では次から確認しない」 was pressed for; 「確認に戻す」 (one) and 「すべて確認に戻す」 make them ask again; 「ありません」 when none |
| SET-111 | 上級設定 → 情報 → 診断 「調べる」 (PC, Android: the app carries the command line) | The command line's `ainum doctor` checks are listed, one to a line with ✓ (green), ▲ (amber), ✕ (red) or ·; 「接続も確かめる」 adds each provider's answer (`--ping`); 「コピー」 copies them; an error says 「調べられませんでした」. iOS and the browser show no 診断 |
| SET-112 | The app's chats run on the command line: 返信の最大文字数, 分担モードの 先に調べる and 分担数の上限 | They show the command line's keys `max_reply_chars`, `coding.investigate_first` and `coding.max_workers` (0, on and 4 when the file says nothing), and a change is written there, not in the table `gui` |
| SET-113 | The app's chats run on the command line: タイトルを考える, タイトルのモデル, AI が役割を選ぶ | They show and write the command line's own keys `title.auto`, `title.model`, `agent_auto`, not the app's table `gui` |
| SET-114 | A file whose title or agent choice is only in the app's table `gui` (from before) | The app still reads it (as the command line does), and the next write moves a non-default value into the command line's key |
| SET-115 | The MCP server editor: 「いつも全部渡す」 | Off by default; on is saved (`alwaysLoad` in the server's settings, which the command line reads too) and shown on when edited again; that server's tools are then sent in full with every request; the switch row is 48 high on a phone and a screen reader says what it does |
| SET-116 | 探して呼ぶ and 切り替える大きさ, the defaults | On and 「常に」 (0) by default; the chat sends every tool in full when it is off, and holds tools back only above the size when one is set; a save that still has the old default size (2000) takes 0, once |
| SET-117 | The app's chats run on the command line: 探して呼ぶ and 切り替える大きさ | They show and write the command line's own keys `tools.on_demand` and `tools.on_demand_tokens` (on and 0 when the file says nothing), not the table `gui` |
| SET-118 | 見た目 → テーマ | Every theme is offered; the app's own ユニバーサル, 高コントラスト and やわらか (checked for contrast on every surface and for telling the state colours apart with every colour vision) come right after AInum, with their Japanese names; AInum stays the default |

## SEC — secrets

The 秘密と API group of データと秘密: the secrets card (every item that holds a key, its {{secret:ID}} name, the hosts, モデルに使わせる, typed secrets) and the http_request card.

| ID | Case | Expected |
|---|---|---|
| SEC-001 | Open データと秘密 on a fresh app | 「秘密と API」 holds the 「秘密」 card (with its (i)) and the 「API を呼ぶ道具」 card; the app's two GitHub tokens are listed, each saying it has no value |
| SEC-002 | A provider with a key and a typed secret exist | Each is listed with {{secret:ID}} (the id made from its name; two equal names are numbered), its name and kind, and its hosts |
| SEC-003 | Any item with a value | The value is never shown |
| SEC-004 | The copy button of an item | {{secret:ID}} goes to the clipboard and 「{{secret:ID}} をコピーしました」 is shown |
| SEC-005 | Turn モデルに使わせる off, then on | Off puts the item in the list of secrets a model may not use; on takes it out; the switch shows it |
| SEC-006 | The hosts line | An app item says its hosts 「（…のアドレスに合わせて、自動で決まります）」; a typed one 「（タップして変えられます）」; none is 「決まっていません」 |
| SEC-007 | An item without a value or without hosts | 「モデルは、いまは使えません：値が入っていません」 / 「…送ってよいホストが決まっていません」 |
| SEC-008 | An item switched off by hand | No 「モデルは、いまは使えません」 line (the switch says it) |
| SEC-009 | 「秘密を追加」 | The editor 「秘密を追加」 with name, value and hosts; with no host it says a model cannot use it by placeholder |
| SEC-010 | Save with a name that cannot be used (PATH, not A–Z/0–9/_) | Refused with the rule; nothing is saved |
| SEC-011 | Type a host that cannot be read | 「「…」はホストとして読めません。」; saving is refused |
| SEC-012 | Type 「*」 as the host | A red warning that it can go anywhere; saving is allowed |
| SEC-013 | Type valid hosts | 「このホストにだけ送れます…」 |
| SEC-014 | Save a new secret with no value and no MCP token | 「値を入れるか、MCP サーバーのトークンを選んでください」; nothing is saved |
| SEC-015 | Save a new secret | It is listed as {{secret:id}}, the sheet closes, 「NAME を保存しました」; the value is not shown |
| SEC-016 | Tap a typed secret and change only its hosts | 「秘密を編集」; the hosts are saved and the value is kept |
| SEC-017 | Edit a typed secret with a new value | The name cannot be changed (it says so); the new value replaces the old |
| SEC-018 | The delete button of a typed secret | It is removed |
| SEC-019 | With an MCP server, pick its token as the value | No value box; saved as an alias listed under 「MCP のトークンの別名…」 with 「MCP サーバー「name」のトークン」; its delete removes it and says so |
| SEC-020 | API を呼ぶ | A switch that is saved (on by default) |
| SEC-021 | 呼び出しの前に確認する | Three chips; 「確認しない」 shows a red warning; the others none |
| SEC-022 | 平文の http も許可 | Saved; on shows a red warning |
| SEC-023 | 応答の文字数の上限, 通信の待ち時間 | A chip is saved |
| SEC-024 | リダイレクトの回数 | 0 reads 「追わない」; a chip is saved |
| SEC-025 | A value that is not one of the chips | It is shown as a chip of its own, chosen |
| SEC-026 | Change API を呼ぶ or 平文の http も許可 | The row is marked, and 「既定に戻す」 puts it back |
| SEC-027 | 320 wide at text size 160 % | Both cards fit with no overflow |

## SHARE — sharing

The 共有 page: the status, the guest side (ask for access, what is shared with me) and the owner side (共有する, the relay, invites, requests, grants), as a SharingController describes them.

| ID | Case | Expected |
|---|---|---|
| SHARE-001 | Nothing wired (the app as it ships) | 「未接続」, 「共有の機能は、まだつながっていません。いまは何も外に出ません。」, ゲスト and オーナー with 0 件 each, no owner switch, and 「申請する」 is off |
| SHARE-002 | Open the page | It asks the relays once; a change of state does not ask again |
| SHARE-003 | A status word from the controller (「接続できません」) | Shown at the top in place of 接続中 / 未接続 |
| SHARE-004 | A problem of the whole service | Shown as a warning line under the status |
| SHARE-005 | 「更新」 (最新の状態) | The relays are asked again |
| SHARE-006 | 「申請する」 while something is being done, or while asking is not possible | The button is off |
| SHARE-007 | 「申請する」, paste an invitation, a name and a note, then 「申請する」 | The three are sent |
| SHARE-008 | A controller that knows only the first four actions | 「申請する」 asks one line (相手の名前かアドレス) and sends it |
| SHARE-009 | 「やめる」 in the request dialog | Nothing is sent |
| SHARE-010 | My requests | 「provider · 返事待ち」 (or the line the app writes); 「取り下げる」 while waiting, 「消す」 once ended |
| SHARE-011 | Providers shared with me | 「共有されたもの」 with the count; each with its owner, its end date and the budget left (「残り 49,984 / 50,000 トークン」) |
| SHARE-012 | 「やめる」 on a shared provider; 「取り下げる」 on a request | Each reaches the controller |
| SHARE-013 | A shared provider with a note and a problem | Both lines are shown, in the colour of a warning |
| SHARE-014 | The switch 「共有する」 | It turns owner sharing on or off |
| SHARE-015 | The switch while something is being done | Nothing happens |
| SHARE-016 | The relay row | Registered: 「host · name」 with 「解除」 and 「招待の作り直し」; not registered: 「登録していません」 with 「登録する」 and no 作り直す |
| SHARE-017 | 「登録する」, then the address, the name and the code | The three are sent |
| SHARE-018 | The register dialog | It starts from the saved relay address; 「やめる」 sends nothing |
| SHARE-019 | A new invitation | Shown once in 「招待ができました」 with the code and the text; the copy buttons copy each; 「閉じる」 forgets it |
| SHARE-020 | 「作り直す」 | A new invitation is asked for |
| SHARE-021 | 「解除」 | It asks first; 「やめる」 keeps the registration, 「解除する」 unregisters |
| SHARE-022 | A controller without the owner side | No 共有する, no リレー, no 「ブロック」; a grant offers only 「取り消す」 |
| SHARE-023 | Registered: the models that could be shared | 「共有できるモデル: N 個」, each model that cannot be shared with its reason, or a warning that there is none yet |
| SHARE-024 | A request waiting for me | 「承認待ち」 with the count; the guest's name, provider, 「指紋 …」 and 「ひとこと: …」 |
| SHARE-025 | 「許可」 with a controller that needs no form | The request is approved at once |
| SHARE-026 | The approval form | Only models that can be given can be ticked; a budget over the cap is said and the confirm button waits; the choice is sent |
| SHARE-027 | The approval form with nothing to share | It says why and cannot be confirmed |
| SHARE-028 | The approval form's first values | 400,000 tokens over the whole time, 60 a minute, 4 at once, 7 days, no tools, no model ticked (so it waits) |
| SHARE-029 | 「やめる」 in the approval form | Nothing is sent |
| SHARE-030 | 「断る」, 「ブロック」 | Each reaches the controller |
| SHARE-031 | A grant | 「一時停止」/「再開」, 「変更」 (the form, then sent), 「取り消す」; an ended one offers nothing and says 「取り消し済み」/「期限切れ」 |
| SHARE-032 | The lines of a grant | Used and left of the budget with its period or 「（期間全体）」, 「呼び出し N 回」, 「… まで」 |
| SHARE-033 | 「変更」 on a grant that cannot change any more | 「この許可は、もう変更できません」 |
| SHARE-034 | The owner's link is broken, rejected or connecting | The line under 共有する says what to do |
| SHARE-035 | Something is being done | Every action button waits |
| SHARE-036 | An action ends | What the controller answers is shown as a toast |
| SHARE-037 | The rows of the page | Short titles and notes; at most 25 rows |
| SHARE-038 | The controller's state changes | The page follows (a request that is gone leaves the page) |
| SHARE-039 | The app's controller is set after the page was built | The page shows the new one |

## WEB — browser version

What differs when the app runs in a browser (Host.web): no device model, no app update, no model download, no local commands.

| ID | Case | Expected |
|---|---|---|
| WEB-001 | The browser version starts and every page is opened | No error |
| WEB-002 | Phone width | The menu bar has no 「モデル」 |
| WEB-003 | The chat with no provider | It never speaks of a device model: 「モデル未設定」 (「モデル未設定 · デモ応答のみ」) |
| WEB-004 | Wide | The history sidebar has no モデル管理 |
| WEB-005 | モデル設定 | No ローカル tile; the wide pane opens on オンライン共通 |
| WEB-006 | 上級設定 | アップデート is one row 「ブラウザ版は、開くたびに最新版を読み込みます」 with the version; no update switches and no ダウンロード group |
| WEB-007 | The settings search | Rows the browser does not show (アップデート, ローカル, ダウンロード, and 診断 and ルール, which only chats on the command line have) are never found (「同時接続数」 finds nothing); the rest is (「添付の数」) |
| WEB-008 | A model choice (使うモデル) | No device model is offered |
| WEB-009 | チャットと作業 → コマンド実行 | 「Android と PC（Windows・macOS・Linux）で使えます」 and no switches |

## A11Y — accessibility (every screen)

Sources: WCAG 2.2 (https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum ,
https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum), Android accessibility
(https://developer.android.com/design/ui/mobile/guides/foundations/accessibility), Flutter accessibility testing
(https://docs.flutter.dev/ui/accessibility/accessibility-testing).

| ID | Case | Expected |
|---|---|---|
| A11Y-001 | Any screen on a phone-width window (< 600 px): chat, history, settings sheet, empty chat, model picker, a provider, every settings section, dark and light | Everything that can be tapped is at least 48 × 48 |
| A11Y-002 | Any screen on a wide window: chat, models page, every settings section, dark and light | Everything that can be clicked is at least 24 × 24 (WCAG 2.5.8) |
| A11Y-003 | A screen reader on any of those screens | Everything that can be tapped has a name it reads (a switch reads its row's title) |
| A11Y-004 | The default theme, dark and light | Every text colour (ink, muted, faint, accent, green, amber, red) on every background (bg, surface, surface2) is 4.5:1 or more |
| A11Y-005 | The other colour themes | No text colour gets less readable than it was on 2026-12-30; a pair that reaches 4.5:1 leaves the known list |
