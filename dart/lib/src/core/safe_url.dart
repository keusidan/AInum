import 'secret_placeholders.dart';

/// The address to open for a link that came from a model, a search result or a web page: only a
/// web address. Other schemes would start another app (`intent:`, `tel:`, `sms:`), read a file
/// (`file:`) or run a script (`javascript:`), and a link in a reply is not something the user wrote.
///
/// Returns null for anything else. Leading and trailing whitespace is trimmed; an address with
/// control characters, a missing host, or a user name (`https://good.example@evil.example/`, a way
/// to make a bad host look like a good one) is refused.
Uri? safeWebUri(String? raw) {
  if (raw == null) return null;
  final text = raw.trim();
  if (text.isEmpty || text.length > 4096) return null;
  if (RegExp(r'[\u0000-\u001f\u007f-\u009f]').hasMatch(text)) return null;
  final schemeEnd = text.indexOf('://');
  if (schemeEnd < 0) return null;
  final afterScheme = text.substring(schemeEnd + 3);
  if (afterScheme.startsWith('/') || afterScheme.startsWith(r'\')) return null;
  final authority = afterScheme.split(RegExp(r'[/?#]')).first;
  if (authority.contains('@') || RegExp(r'\s').hasMatch(authority)) {
    return null;
  }
  final uri = Uri.tryParse(text);
  if (uri == null) return null;
  final scheme = uri.scheme.toLowerCase();
  if (scheme != 'http' && scheme != 'https') return null;
  if (uri.host.isEmpty || uri.userInfo.isNotEmpty || uri.host.contains('%')) {
    return null;
  }
  try {
    if (uri.hasPort && (uri.port < 1 || uri.port > 65535)) {
      return null;
    }
  } on FormatException {
    return null;
  }
  return uri;
}

/// Whether a key or token sent to [url] would travel in the clear: `http://` to a host that is not on
/// the device or on a home network (`localhost`, `127.x`, `10.x`, `192.168.x`, `172.16-31.x`, `*.local`,
/// `*.lan`, `*.home.arpa`, a plain name without a dot). Anyone on the path (a café's Wi-Fi) can read it.
/// `https://` and a server in the house are fine; anything else is worth a warning, not a refusal (the
/// user may know better).
bool sendsSecretsInTheClear(String url) {
  final uri = Uri.tryParse(url.trim());
  if (uri == null || uri.scheme.toLowerCase() != 'http' || uri.host.isEmpty)
    return false;
  var rawHost = uri.host;
  if (rawHost.startsWith('[') && rawHost.endsWith(']')) {
    rawHost = rawHost.substring(1, rawHost.length - 1);
  }
  final host = SecretHosts.normalizeHost(rawHost);
  if (host == null) return false;
  if (host == 'localhost' ||
      host.endsWith('.local') ||
      host.endsWith('.lan') ||
      host.endsWith('.home.arpa'))
    return false;
  return !SecretHosts.isPrivate(host);
}
