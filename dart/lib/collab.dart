/// Collaboration protocol v1: sharing model access without sharing the API key.
///
/// Pure Dart port of `rust/src/collab/` following `spec/collab/README.md` and the golden vectors in
/// `spec/collab/vectors/`. The guest side builds signed requests ([GuestClient]); the owner side keeps its own
/// copy of the approved grants and serves jobs with the real key from the caller's secret store
/// ([OwnerAgent], [OwnerSocket]). The key never leaves the process except in the upstream provider call.
library;

export 'src/collab/chat.dart';
export 'src/collab/client.dart';
export 'src/collab/clock.dart';
export 'src/collab/crypto.dart';
export 'src/collab/ed25519_strict.dart';
export 'src/collab/grant.dart';
export 'src/collab/meter.dart';
export 'src/collab/owner_agent.dart';
export 'src/collab/owner_socket.dart';
export 'src/collab/protocol.dart';
export 'src/collab/relay_http.dart';
export 'src/collab/scope.dart';
export 'src/collab/upstream_http.dart';
