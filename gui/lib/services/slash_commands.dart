/// The `/` commands of the input, as the terminal has them.
///
/// The app runs some itself, in every chat ([SlashCommands.app]: `/new`, `/compact`, `/context`, `/export`), some
/// only where the chat runs on the command line ([SlashCommands.commandLineOnly]: `/undo`, `/mode`), and asks the
/// command line for the rest ([SlashCommands.fromCommandLine]: `/init`, `/memory` and the custom commands of
/// `.ainum/commands/*.md`). A `/` text that names none of them is sent as a message, as before.
library;

/// Where a command comes from.
enum SlashKind {
  /// The app runs it.
  app,

  /// The app runs it, in a chat on the command line only.
  commandLine,

  /// The command line's own (`/init`, `/memory`).
  builtIn,

  /// A custom command of the project or the user (`.ainum/commands/<name>.md`).
  custom,
}

/// One command: its name without the `/`, what it does, and where it comes from.
class SlashCommand {
  const SlashCommand(this.name, this.description, this.kind);

  final String name;
  final String description;
  final SlashKind kind;
}

abstract final class SlashCommands {
  /// The ones the app runs in every chat.
  static const app = [
    SlashCommand('new', '新しい会話を始めます', SlashKind.app),
    SlashCommand('compact', '会話の前半を、いま要約します', SlashKind.app),
    SlashCommand('context', '次に送るトークンの内訳を見ます', SlashKind.app),
    SlashCommand('export', 'この会話を Markdown で保存します', SlashKind.app),
  ];

  /// The ones the app runs only in a chat on the command line.
  static const commandLineOnly = [
    SlashCommand('undo', '最後の返信で変わったファイルを元に戻します', SlashKind.commandLine),
    SlashCommand('mode', '権限を変えます（/mode ask・auto-edit・plan・yolo。何も付けないと次へ）', SlashKind.commandLine),
  ];

  /// The command line's list (`commands/list`) as commands: `builtin` and `custom`.
  static List<SlashCommand> fromCommandLine(Object? list) => [
    if (list is List)
      for (final c in list)
        if (c is Map && c['name'] is String && (c['name'] as String).isNotEmpty)
          SlashCommand(
            c['name'] as String,
            c['description'] is String ? c['description'] as String : '',
            c['kind'] == 'builtin' ? SlashKind.builtIn : SlashKind.custom,
          ),
  ];

  /// `(name, args)` of a text that starts with `/name` (a name of letters, digits, `-`, `_`, `.`, `:`), or null.
  static (String, String)? parse(String text) {
    final m = RegExp(r'^/([A-Za-z0-9][A-Za-z0-9_.:\-]*)(?:\s+([\s\S]*))?$').firstMatch(text.trim());
    if (m == null) return null;
    return (m.group(1)!, (m.group(2) ?? '').trim());
  }

  /// The commands of [all] whose name starts with what is typed after the `/` of [text], while only a name is
  /// typed (no space yet); none otherwise.
  static List<SlashCommand> matching(String text, List<SlashCommand> all) {
    if (!text.startsWith('/') || text.contains(RegExp(r'\s'))) return const [];
    final typed = text.substring(1).toLowerCase();
    return [for (final c in all) if (c.name.toLowerCase().startsWith(typed)) c];
  }
}
