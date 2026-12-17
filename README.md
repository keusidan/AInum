<p align="center">
  <img src="brand/ainum-logo.png" alt="AInum" width="480">
</p>

# AInum

AInum は、コーディング／チャットの AI アシスタントを 1 つにまとめたリポジトリです（旧名 ARCE.AI）。ターミナルで使う CLI、Android・iOS・Windows・macOS・Linux の GUI アプリ、共同利用のための relay、それらが共有する仕様とコア（`spec/` `rust/` `dart/`）が入っています。

`ainum` は、CLI の `arce` と同じコマンドをそのまま動かし、そのうえで GUI の起動・自己更新・診断・relay の起動を足した 1 つの入口です。

## 構成

| ディレクトリ | 中身 |
|---|---|
| `ainum/` | ランチャー `ainum`（`arce` と同じコマンド ＋ `gui` `update` `doctor` `relay`） |
| `cli/` | CLI `arce`（Rust） |
| `gui/` | GUI アプリ（Flutter。Android・iOS・Windows・macOS・Linux） |
| `relay/` | 共同利用の relay `ainum-relay`（Rust） |
| `rust/` | 共有コア `arce_base`（Rust） |
| `dart/` | 共有コア `arce_ai_base`（Dart。`gui/` が `../dart` として使う） |
| `spec/` | 仕様（JSON）と、Rust・Dart が同じ結果になることを確かめるテストベクトル |
| `brand/` | ロゴとアイコン |

Cargo の workspace は `rust` `cli` `ainum` `relay` です。GUI は Flutter で、Cargo には入っていません。

## インストール

### デスクトップアプリに同梱の CLI

Windows・macOS・Linux の GUI アプリのリリースには、どれにも CLI（`ainum` と `arce`）が `bin/` フォルダに入っています（Linux は `bin/ainum`、Windows は `bin\ainum.exe`、macOS は `AInum.app/Contents/Resources/bin/ainum`）。PATH に足すには:

```sh
<アプリのフォルダ>/bin/ainum path --add    # シェルの起動ファイル（Windows はユーザーの Path）に足す。もう一度実行しても何もしない
<アプリのフォルダ>/bin/ainum path          # 足す行を表示するだけ（自分で足すとき）
```

`ainum --help` の最後にも、このインストールでの足し方が出ます。足したあとは新しいターミナルを開いてください。同梱の CLI はアプリといっしょに更新されるので、`ainum update` は自分だけを置き換えず、アプリごと（中の CLI も含めて）更新します。`ainum gui` はまず隣のアプリを起動します。

Android では、アプリの Linux 環境に `ainum` と `arce` が最初から入っていて、PATH も通っています。

### CLI だけを入れる

macOS / Linux。ダウンロードして中身を読んでから実行してください（ネットワークから直接シェルに流し込むことはしません）。

```sh
curl -fsSLO https://raw.githubusercontent.com/keusidan/AInum/main/install.sh
less install.sh
sh install.sh                 # 最新の ainum-v* リリース。版を決めるなら --version 0.1.0
```

Windows（PowerShell）:

```powershell
Invoke-WebRequest https://raw.githubusercontent.com/keusidan/AInum/main/install.ps1 -OutFile install.ps1
powershell -ExecutionPolicy Bypass -File .\install.ps1    # 版を決めるなら -Version 0.1.0
```

どちらも、リリースのアーカイブを取ってきて、同じリリースの `.sha256` と照合してから、`ainum` と `arce`（同じプログラム）を `~/.local/bin`（Windows は `%LOCALAPPDATA%\AInum\bin`）に入れます。照合に失敗したら何も入れません。もう一度実行しても安全で、同じ版なら何もしません（`--force` / `-Force` で入れ直し）。PATH に無いときは、足す行を表示します。

ソースから入れる場合:

```sh
cargo install --path ainum    # ainum
cargo install --path cli      # arce だけ欲しいとき
```

## コマンド

`ainum` は `arce` と同じです。`ainum -p "..."` も、対話の `ainum` も、`ainum config` `ainum providers` なども変わりません（使い方は [cli/README.md](cli/README.md)）。

```sh
ainum                                     # 対話
ainum -p "README の誤字を直して" --mode auto-edit
git diff | ainum -p "この差分をレビューして"
```

`ainum` が先に受け取るのは、最初の引数が次のときだけです。

| コマンド | 働き |
|---|---|
| `ainum gui` | インストール済みの GUI アプリを探して起動（PATH の `ainum-gui`、各 OS の標準の場所、環境変数 `AINUM_GUI`）。無ければダウンロード先を表示。いくつも見つかったときは一番新しいバージョンを起動し、ほかの場所も表示する。`--help` 以外の引数はエラーで止まる |
| `ainum update [--check]` | `ainum` とインストール済みの GUI アプリを、最新の `ainum-v*` と同じバージョンにそろえて更新。SHA-256 を照合してから置き換える。`--check` は確かめるだけ |
| `ainum cli update` / `ainum gui update` | CLI だけ、または GUI アプリだけを更新（オプションは `ainum update` と同じ） |
| `ainum path [--add]` | このプログラムのフォルダと、PATH に入っているかを表示し、足すコマンドを示す。`--add` で実際に足す（ユーザーの設定だけ。何度実行しても同じ） |
| `ainum doctor` | 版、設定の場所、`arce` / GUI / relay があるか、端末の機能を表示してから、`arce doctor` を実行 |
| `ainum relay [引数]` | 共同利用の relay を起動（relay は `ainum` に内蔵。`--listen` などの引数と `AINUM_RELAY_*` 環境変数が使える） |
| `ainum share ...` | 共同利用：自分のキーを人に使わせる（`share owner ...`）、人のキーを借りる（`share join <招待>`）。キーは渡さず、持ち主の側が代わりに送る |
| `ainum --version` | `ainum` の版 |

`arce` という名前のコピーは、ランチャーのコマンドを持たない、ふつうの `arce` として動きます。

## GUI アプリ

OS ごとの [GitHub Releases](https://github.com/keusidan/AInum/releases) からダウンロードします。タグは OS ごとに分かれています。

| OS | タグ | ファイル |
|---|---|---|
| Android | `vX.Y.Z` | `AInum-vX.Y.Z-android.apk` |
| iOS | `ios-vX.Y.Z` | `AInum-vX.Y.Z-ios-unsigned.ipa`（未署名） |
| Windows | `windows-vX.Y.Z` | `AInum-vX.Y.Z-windows-x64.zip` |
| macOS | `macos-vX.Y.Z` | `AInum-vX.Y.Z-macos.zip` |
| Linux | `linux-vX.Y.Z` | `AInum-vX.Y.Z-linux-x64.tar.gz` |

GUI は、アプリの中の「アップデート」か `ainum update`（GUI だけなら `ainum gui update`）で更新します。CLI の `ainum-v*` リリースと、GUI の OS ごとのリリース（`linux-v*`・`windows-v*`・`macos-v*`）は同じバージョンで出るので、`ainum update` は両方を同じバージョンにそろえます。GUI の Linux と Windows 版は x64 だけです。

## ビルドとテスト

Rust（CLI・ランチャー・relay・共有コア）:

```sh
cargo build --release -p ainum
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Dart の共有コア:

```sh
cd dart && dart pub get && dart analyze && dart test
```

GUI アプリ（Flutter 3.47.6）:

```sh
git clone --recurse-submodules https://github.com/keusidan/AInum   # サブモジュールは Android のビルドにだけ必要
cd gui
flutter pub get
flutter analyze && flutter test
flutter run -d linux          # windows / macos / android / ios も同様
```

Linux でのビルドに要るパッケージや、Android の SDK・NDK は [gui/README.md](gui/README.md) にあります。

## 共同利用（collaboration）

自分のモデルを、他の人に使ってもらうための仕組みです。owner-side proxy（持ち主の側が代理で呼ぶ）方式で、**キーは渡しません**。使う人（guest）は relay に、OpenAI 互換のリクエストと、持ち主が発行した許可（grant）のトークンを送ります。relay はそれを持ち主のエージェントに中継し、持ち主の側がプロバイダを本物のキーで呼んで、答えを返します。キーは持ち主の端末から出ず、relay にも guest にも渡りません。許可には使える範囲（scope）と予算があり、使った分は計量されます。仕様は `spec/collab/` にあります。

## ライセンス

MIT License。[LICENSE](LICENSE) を見てください。
