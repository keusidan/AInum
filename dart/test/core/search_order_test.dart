import 'package:arce_ai_base/src/core/search.dart';
import 'package:test/test.dart';

void main() {
  group('SearchOrder.resolve', () {
    test('with nothing saved: the server, the APIs as listed, then DuckDuckGo', () {
      expect(
        SearchOrder.resolve(const [], searxngSet: true, apiIds: const ['brave', 'lan'], duckDuckGo: true),
        ['searxng', 'api:brave', 'api:lan', 'duckduckgo'],
      );
    });

    test('the saved order first; what is not saved yet follows; what is gone or off is dropped', () {
      expect(
        SearchOrder.resolve(const ['duckduckgo', 'api:old', 'api:lan', 'searxng'], searxngSet: true, apiIds: const ['brave', 'lan'], duckDuckGo: true),
        ['duckduckgo', 'api:lan', 'searxng', 'api:brave'],
      );
      expect(
        SearchOrder.resolve(const ['duckduckgo', 'searxng'], searxngSet: false, apiIds: const [], duckDuckGo: false),
        isEmpty,
      );
    });

    test('no id twice', () {
      expect(SearchOrder.resolve(const ['searxng', 'searxng'], searxngSet: true, apiIds: const [], duckDuckGo: false), ['searxng']);
    });
  });

  test('SearchOrder.move swaps with the neighbour, and does nothing at the ends', () {
    const order = ['a', 'b', 'c'];
    expect(SearchOrder.move(order, 'b', -1), ['b', 'a', 'c']);
    expect(SearchOrder.move(order, 'b', 1), ['a', 'c', 'b']);
    expect(SearchOrder.move(order, 'a', -1), order);
    expect(SearchOrder.move(order, 'c', 1), order);
    expect(SearchOrder.move(order, 'x', 1), order);
  });

  test('SearchOrder.isLocalAddress: this device and private networks are local', () {
    for (final url in [
      'http://localhost:8080/search',
      'http://127.0.0.1:8888',
      'http://192.168.0.10:8080',
      'http://10.0.0.2',
      'http://172.20.1.1',
      'http://100.100.1.1',
      'http://nas.local:8888',
      'http://searx.lan',
      'http://box.home.arpa',
      'http://nas:8080',
      'http://[fd00::1]:8080',
    ]) {
      expect(SearchOrder.isLocalAddress(url), isTrue, reason: url);
    }
    for (final url in ['https://api.search.brave.com/res/v1/web/search', 'http://172.32.0.1', 'http://8.8.8.8', '', 'not a url']) {
      expect(SearchOrder.isLocalAddress(url), isFalse, reason: url);
    }
  });

  test('SearchApiConfig.isLocal reads the address with the {query} marks in it', () {
    const local = SearchApiConfig(id: 'a', name: 'a', url: 'http://192.168.1.2:8080/search?q={query}&format=json');
    const online = SearchApiConfig(id: 'b', name: 'b', url: 'https://api.tavily.com/search');
    expect(local.isLocal, isTrue);
    expect(online.isLocal, isFalse);
    expect(SearchApiConfig.presets['SearXNG']!.isLocal, isTrue);
  });
}
