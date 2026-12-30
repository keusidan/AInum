/// `@path` in a message: the command line attaches that file of the working folder (or lists that folder) when
/// it sends the message. The input offers the files that match what is typed after the `@`.
library;

/// An `@` that is being typed: where it starts in the text and what follows it up to the caret.
class AtMention {
  const AtMention(this.start, this.query);

  /// The index of the `@`.
  final int start;

  /// What is typed after it (no space).
  final String query;

  /// The `@` being typed in [text] at [caret]: one at the start or after a space, with no space between it and
  /// the caret; null when there is none.
  static AtMention? at(String text, int caret) {
    if (caret < 0 || caret > text.length) return null;
    final before = text.substring(0, caret);
    final at = before.lastIndexOf('@');
    if (at < 0) return null;
    if (at > 0 && !RegExp(r'\s').hasMatch(before[at - 1])) return null;
    final query = before.substring(at + 1);
    if (query.contains(RegExp(r'\s')) || query.contains('@')) return null;
    return AtMention(at, query);
  }

  /// [text] with this mention, up to [caret], replaced by `@path ` and the caret after it.
  (String, int) replace(String text, int caret, String path) {
    final inserted = '@$path ';
    final rest = text.substring(caret);
    return ('${text.substring(0, start)}$inserted${rest.startsWith(' ') ? rest.substring(1) : rest}', start + inserted.length);
  }
}
