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
