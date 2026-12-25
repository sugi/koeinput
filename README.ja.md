# KoeInput

KoeInput は、Linux 向けのローカル日本語音声入力です。
キーを押しながら話すと、入力中のアプリに文字が入ります。
fcitx5 のアドオンとして動くので、Mozc はそのまま使えます。
音声認識（sherpa-onnx、CPU のみ）はすべて手元のパソコンで行い、音声も文字も外に送りません。

[English version](README.md)

## 必要なもの

- amd64 (x86-64) の Linux、fcitx5、ユーザーセッションバス（systemd のユーザーセッション）。
- マイク。
- 標準モデルのための空きメモリ約 2 GB と、ディスクの空き約 1.2 GB（モデルは約 0.7 GB ですが、アーカイブを保存してから展開します）。

arm64 には対応していません。

## インストール

パッケージは 2 つあります。

- `koeinput`: デーモン、`koeinput` コマンド、systemd ユーザーユニット、D-Bus サービスファイル、モデルカタログ、IT 用語のリスト。
- `fcitx5-koeinput`: fcitx5 アドオン。同じバージョンの `koeinput` が必要です。

Debian 13 (trixie)、Debian testing (forky) と unstable (sid)、Ubuntu 24.04、Ubuntu 26.04、Fedora 44、Arch Linux 向けにビルドします。
パッケージのファイルは[リリース](https://github.com/sugi/koeinput/releases)にあります。ソースからのビルド方法は [docs/development.md](docs/development.md#packages) にあります（英語）。

### Debian / Ubuntu

apt リポジトリを登録します。コマンドは Debian 13、testing (forky)、unstable (sid)、Ubuntu 24.04、26.04 で共通です。以後は `sudo apt update && sudo apt upgrade` で KoeInput も更新されます。

```sh
sudo apt update && sudo apt install ca-certificates curl &&
sudo curl -fsSL -o /usr/share/keyrings/koeinput.asc \
  https://github.com/sugi/koeinput/releases/latest/download/koeinput.asc &&
echo 'deb [signed-by=/usr/share/keyrings/koeinput.asc] https://github.com/sugi/koeinput/releases/latest/download ./' |
  sudo tee /etc/apt/sources.list.d/koeinput.list &&
sudo chmod 644 /usr/share/keyrings/koeinput.asc /etc/apt/sources.list.d/koeinput.list &&
sudo apt update && sudo apt install koeinput fcitx5-koeinput
```

[リリース](https://github.com/sugi/koeinput/releases)から 2 つの `.deb` をダウンロードして入れることもできます。この場合は自動では更新されません。

```sh
sudo apt install ./koeinput_0.2.0-1_amd64.deb ./fcitx5-koeinput_0.2.0-1_amd64.deb
```

### Fedora

```sh
sudo dnf install ./koeinput-0.2.0-1.fc44.x86_64.rpm ./fcitx5-koeinput-0.2.0-1.fc44.x86_64.rpm
```

### Arch Linux

```sh
sudo pacman -U koeinput-0.2.0-1-x86_64.pkg.tar.zst fcitx5-koeinput-0.2.0-1-x86_64.pkg.tar.zst
```

インストールしただけでは常駐しません。fcitx5 がアドオンを読み込んだとき（または `koeinput status` などを実行したとき）に D-Bus がデーモンを起動します。

### 音声認識モデルのインストール

パッケージにモデルは入っていません。ユーザーごとに 1 回、標準モデル（約 490 MB）をインストールします。

```sh
koeinput model install parakeet-ja
```

音声区間検出（Silero VAD）も一緒にダウンロードします。
ダウンロード済みのアーカイブを使うときは `--from-file <アーカイブ>` を付けます。複数のファイルからなるモデルでは、ファイルを置いたディレクトリを指定します。`--from-file` を付けても、Silero VAD がなければダウンロードします。完全にオフラインで入れるときは、先に `koeinput model install silero-vad --from-file silero_vad.onnx` を実行してください。
デーモンが動いているときは `systemctl --user restart koeinput` を実行してください。デーモンはモデルを起動時にしか探しません。

次に fcitx5 を再起動して、アドオンを読み込ませます。Plasma では、システム設定の「仮想キーボード」で一度「なし」にしてから「Fcitx 5」を選び直します。
確認します。

```sh
koeinput status
```

モデルの読み込みが終わると（数秒かかります）、`ready: yes` とモデルの ID が出ます。

## 使い方

文字を入力できる場所にフォーカスして、ホットキー（標準は右 Alt）を使います。

- 押したまま話して、離します。キーを離すとすぐに確定します。
- 短く押して話し、もう一度押します。長い文章向けです。
- Esc で取り消します。録音中に他のキーを押しても取り消されます（Shift や Ctrl だけなら取り消されません）。話し終えたあとに他のキーを押すと、表示が消えるだけで、文字は入ります。
- 録音は 2 分で自動的に止まります（`max_length_ms`）。
- Mozc で変換中のときは、ホットキーは何もしません。パスワード欄では録音しません。

「録音中」の表示は、いつも fcitx5 のパネルに出ます。認識できたところまでの文字は、下の設定に従って、アプリまたはパネルに出ます。
キーボード配列で右 Alt が AltGr になる場合は、設定で別のホットキーを選んでください。

### 設定

システム設定の「入力メソッド」から「アドオンの設定」を開き、KoeInput を選びます（`fcitx5-configtool` でも開けます）。

- ホットキー、「短く押したら録音を続ける」、「短押しとみなす時間（ミリ秒）」。
- 話している途中の文字: 「アプリの中」（標準）は文字欄に下線付きで出します。「パネル」は fcitx5 のパネルに出します。「表示しない」は状態だけを出します。
- 途中の文字をパネルに出すアプリ: 必ずパネルを使うアプリのプログラム名です。フォーカスを外すと入力中の文字を確定してしまうアプリ（Chrome や Discord など）に使います。アプリの名前は、そのアプリの文字欄にフォーカスして `fcitx5-diagnose` を実行し、D-Bus から取得したデバッグ情報の `program:` の行で確認できます。
- 途中の文字を末尾だけ出すアプリ、末尾だけ出すときの文字数（初期値は 30）: ターミナルは途中の文字を 1 行に描き、ウィンドウの端で切ってしまうため、長いと末尾が見えません。ここに入れたアプリでは、指定した文字数より長い途中の文字を `…` と末尾の文字だけで表示します（`…` も 1 文字に数えます）。確定する文字は常に全文を入力します。アプリの名前は上と同じ方法で確認できます。WezTerm は `org.wezfurlong.wezterm` です。

### 辞書

認識を間違えやすい語を直せます。変更は次の録音から反映され、再起動は要りません。

```sh
koeinput dict add 誤認識される形 正しい形
koeinput dict remove 誤認識される形
koeinput dict list
```

内容は `~/.config/koeinput/dictionary.tsv` に保存されます。

### IT 用語

IT 用語は、カタカナや、大文字と小文字が違う形で認識されがちです。KoeInput には約 700 語の用語リストが付いていて、正しい表記に直します。たとえば「カーゴテスト」は `cargo test`、`github` は `GitHub` になります。

用語は読みで照合するので、表記の揺れを 1 つずつ登録する必要はありません。用語の追加には、読みをかなで指定します。

```sh
koeinput term add "cargo test" "カーゴ テスト"
koeinput term add Rust ラスト --context クレート,cargo   # どれかの語が同じ文章にあるときだけ直す
koeinput term disable Slack     # 付属の用語を無効にする
koeinput term remove Rust       # 自分で追加した用語を削除する
koeinput term list              # 自分の用語の一覧。--all で付属の用語も表示
```

- 読みが普通の言葉でもある用語には、`--context` を付けてください。「ラスト」だけの文章は変わりません。
- 自分で追加した用語は、同じ用語の付属の設定より優先されます。上の「辞書」が先に働き、辞書で直した部分を用語リストが変えることはありません。
- 内容は `~/.config/koeinput/terms.tsv` に保存され、変更は次の録音から反映されます。
- 付属のリストを使わない場合は、`~/.config/koeinput/config.toml` に `builtin_terms = false` を書き、`systemctl --user restart koeinput` を実行します。

### モデル

```sh
koeinput model list                  # カタログ、インストール済みモデル、ライセンス
koeinput model install ID            # ダウンロードしてインストール
koeinput model use ID                # インストール済みモデルを標準にする
koeinput model use ID --final        # 確定テキストを仕上げる第 2 のモデル（仕上げ用モデル）
koeinput model use --final none      # 仕上げ用モデルを使うのをやめる
```

`model use` は、`--final` の有無にかかわらず、実行後に `systemctl --user restart koeinput` が必要です。

`cohere-transcribe-2`（Cohere Transcribe 2.0）は、仕上げ用のモデルです。ダウンロードは約 2.1 GB で、インストール後も同じだけディスクを使います。

```sh
koeinput model install cohere-transcribe-2
koeinput model use cohere-transcribe-2 --final
```

仕上げ用モデルは、発話をチャンクごとにもう一度認識します。チャンクとは、長めの間（ま）で区切った話の区間です（下を参照）。間に入った時点でそのチャンクの認識を始めるので、話し終えたときに残っているのは、ふつう最後のチャンクだけです。途中の文字は標準モデルのままです。
精度が上がることがありますが、遅くなり、メモリも多く使います（`cohere-transcribe-2` では合計で約 3.1 GiB）。
`final_full_max_ms`（30 秒）は、チャンク 1 つの長さと、話し終えた時点でまだ認識していない音声の合計の上限です。合計は新しいチャンクから順に使います。上限を超えるチャンクは標準モデルの区間ごとの結果になります。
確定テキストでは文の区切りが残ります。約 1 秒の間があると新しい文になり、文末には `。` が付きます。丁寧な質問（`ですか` など）のあとは `？` です。
この間の長さは `~/.config/koeinput/config.toml` の `final_split_silence_ms`（ミリ秒）で変えられ、`0` にすると区切りません。
短い間は文の途中のままです。`です` や `ます` などの丁寧な文末の直後にある `、` は `。` に直します。丁寧な質問のあとなら `？` です。`すみません、` と `すいません、` の `、` はそのままです。
モデルの比較は [docs/spike-results.md](docs/spike-results.md)（英語）に、`cohere-transcribe-2` と用語リストの測定は [docs/final-accuracy-results.md](docs/final-accuracy-results.md)（英語）にあります。どちらも 1 人の録音での結果なので、目安として見てください。
各モデルの出どころとライセンスは [docs/models.md](docs/models.md)（英語）にあります。

## プライバシー

- 認識はすべてローカルで行います。音声も文字も外に送りません。
- ネットワークを使うのは、モデルのダウンロードだけです。`cohere-transcribe-2` は Hugging Face（huggingface.co/sakurasui/cohere-transcribe-2.0-sherpa-onnx-int8）から、ほかのモデルは sherpa-onnx プロジェクトの GitHub リリースページ（github.com/k2-fsa/sherpa-onnx、リリース `asr-models`）から取得します。どちらのサイトも、ダウンロードを自社のファイルサーバーに転送します。
- 認識した文字はログに書きません。デーモンに `KOEINPUT_LOG_TEXT=1` を設定すると書くようになります。デバッグ専用です。

## 困ったとき

```sh
koeinput status                  # デーモン、モデル、仕上げ用モデルの状態
journalctl --user -u koeinput    # デーモンのログ
systemctl --user restart koeinput
```

- `ready: no`: モデルを読み込み中か、未インストールか、インストール後にデーモンを再起動していません。理由は `journalctl --user -u koeinput` で分かります。
- 状態表示が出ない、または録音も始まらない: fcitx5 を再起動し、`fcitx5-koeinput` がインストールされ、入力メソッドの設定で有効になっているか確認してください。
- アドオンのメッセージは fcitx5 の出力にあります。KWin が fcitx5 を起動している場合は `journalctl --user -b | grep -i koeinput` で探せます。
- `man koeinput` に全コマンドの説明があります。

## ライセンスと帰属表示

KoeInput は [MIT](LICENSE-MIT) または [Apache-2.0](LICENSE-APACHE) のどちらかを選べるデュアルライセンスです。

実行ファイルは [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)（Apache-2.0）、ONNX Runtime（MIT）などの、寛容なライセンスのコードを静的にリンクしています。Eigen だけは MPL-2.0（ファイル単位のコピーレフト）です。
GPL のコードは含みません。音声合成なしの sherpa-onnx アーカイブでビルドし、`scripts/check-no-gpl` が毎回確認します。
ライセンス文と著作権表示は、Debian / Ubuntu では `/usr/share/doc/koeinput/copyright`、Fedora / Arch では `/usr/share/licenses/koeinput/` に入ります。[debian/copyright](debian/copyright) にまとめてもあります。

音声認識モデルはパッケージに含まれず、それぞれ別のライセンスです。標準モデルは CC-BY-4.0 で、モデルを配布するときは [docs/models.md](docs/models.md) の帰属表示が必要です。`koeinput` パッケージは同じファイルを `/usr/share/doc/koeinput/models.md` に入れます。

## 関連ドキュメント

- [docs/development.md](docs/development.md): ビルド、テスト、パッケージング（英語）。
- [docs/release.md](docs/release.md): リリース手順（英語）。
- [docs/decisions.md](docs/decisions.md): 設計の判断（英語）。
