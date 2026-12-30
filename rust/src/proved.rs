//! What must never be wrong, written in Lean with its proofs. `lean!` includes the Rust code generated from
//! it (`.leanfran/rust/cache/`), so building needs no Lean. After a change here, Lean must check the proofs
//! again and write the code and `proved.txt` (build.rs refuses anything else):
//! `leanfran --lang rust check --require proved` in this crate.
//!
//! [`rules`]: how a shell line splits into its commands, and whether a tool call runs, asks or is refused.
//! `permissions.rs` matches the rules of the user and passes the results on.

leanfran::lean! {
    pub mod rules;
    r#"
    /-- The program that reads the line. -/
    inductive Shell where
      /-- `sh`, dash and bash. -/
      | posix
      /-- `cmd` of Windows. -/
      | cmd

    /-- How a shell reads the next character of a line. `start`: a word may begin
        here, so that `#` begins a comment. -/
    inductive Quote where
      | plain (start : Bool)
      /-- After a backslash, inside double quotes or not. -/
      | escaped (double start : Bool)
      | single
      | double
      | comment

    def isBlank (c : Char) : Bool := c == ' ' || c == '\t' || c == '\n'

    /-- The characters that end a command. -/
    def isSeparator (shell : Shell) (c : Char) : Bool :=
      match shell with
      | .posix => c == '&' || c == '|' || c == ';' || c == '\n'
      | .cmd => c == '&' || c == '|'

    /-- Redirections, subshells and functions. -/
    def isOperator (c : Char) : Bool := c == '<' || c == '>' || c == '(' || c == ')'

    def nextPosix : Quote → Char → Quote
      | .plain start, c =>
        if c == '\\' then .escaped false start
        else if c == '\'' then .single
        else if c == '"' then .double
        else if c == '#' && start then .comment
        else .plain (isBlank c || isSeparator .posix c || isOperator c)
      | .escaped true _, _ => .double
      | .escaped false start, c => .plain (c == '\n' && start)
      | .single, c => if c == '\'' then .plain false else .single
      | .double, c =>
        if c == '\\' then .escaped true false
        else if c == '"' then .plain false
        else .double
      | .comment, c => if c == '\n' then .plain true else .comment

    /-- `cmd` knows only double quotes. -/
    def nextCmd : Quote → Char → Quote
      | .double, c => if c == '"' then .plain true else .double
      | _, c => if c == '"' then .double else .plain true

    def next : Shell → Quote → Char → Quote
      | .posix => nextPosix
      | .cmd => nextCmd

    def isNameChar (c : Char) : Bool := c.isAlphanum || c == '_'

    /-- Whether `$` with `rest` after it is more than the value of a variable:
        `$(..)`, `$'..'`, `$[..]`, and every `${..}` that is not only a name. -/
    def substitutes : List Char → Bool
      | '(' :: _ => true
      | '\'' :: _ => true
      | '[' :: _ => true
      | '{' :: rest =>
        !(rest.head?.any isNameChar && (rest.dropWhile isNameChar).head? == some '}')
      | _ => false

    /-- Whether the character `c` can run a command that the split does not show. -/
    def hides (shell : Shell) (q : Quote) (c : Char) (rest : List Char) : Bool :=
      match shell, q with
      | .posix, .plain _ => c == '`' || c == '$' && substitutes rest || isOperator c || c == '\r'
      | .posix, .double => c == '`' || c == '$' && substitutes rest
      | .posix, _ => false
      | .cmd, .double => c == '\n' || c == '\r' || c == '%' && rest.contains '%'
      | .cmd, _ =>
        c == '\n' || c == '\r' || c == '%' && rest.contains '%' || c == '^' || isOperator c

    /-- Whether `c` ends a command here. -/
    def separates (shell : Shell) (q : Quote) (c : Char) : Bool :=
      match q with
      | .plain _ => isSeparator shell c
      | .comment => c == '\n'
      | _ => false

    /-- Whether a line may end here: no quotes are open. -/
    def closed : Quote → Bool
      | .plain _ => true
      | .escaped double _ => !double
      | .comment => true
      | _ => false

    /-- The commands of a line. `part` is the current one and `done` the ones before,
        both backwards. -/
    def splitFrom (shell : Shell) (q : Quote) (part : List Char) (done : List (List Char)) :
        List Char → Option (List (List Char))
      | [] => if closed q then some (part.reverse :: done).reverse else none
      | c :: rest =>
        if hides shell q c rest then none
        else if separates shell q c then splitFrom shell (next shell q c) [] (part.reverse :: done) rest
        else splitFrom shell (next shell q c) (c :: part) done rest

    /-- The commands of a line, or `none` if it does more than run commands one after
        another. -/
    def split (shell : Shell) (line : List Char) : Option (List (List Char)) :=
      splitFrom shell (.plain true) [] [] line

    /-- How the shell reads the character after `before`. -/
    def quoteAfter (shell : Shell) (before : List Char) : Quote :=
      before.foldl (next shell) (.plain true)

    /-- The parts with the separators between them. -/
    def weave : List (List Char) → List Char → List Char
      | part :: parts, s :: separators => part ++ s :: weave parts separators
      | part :: _, [] => part
      | [], _ => []

    /-- The same without the accumulators, for the proofs. -/
    def parts (shell : Shell) (q : Quote) : List Char → Option (List (List Char))
      | [] => if closed q then some [[]] else none
      | c :: rest =>
        if hides shell q c rest then none
        else match parts shell (next shell q c) rest with
          | none => none
          | some ps => if separates shell q c then some ([] :: ps) else
            match ps with
            | [] => none
            | p :: ps => some ((c :: p) :: ps)

    def attach (part : List Char) (done : List (List Char)) : List (List Char) → List (List Char)
      | [] => []
      | p :: ps => done.reverse ++ (part.reverse ++ p) :: ps

    theorem parts_ne_nil {shell : Shell} {q : Quote} {l : List Char} {ps : List (List Char)}
        (h : parts shell q l = some ps) : ps ≠ [] := by
      cases l with
      | nil => simp only [parts] at h; split at h <;> cases h; simp
      | cons c rest =>
        simp only [parts] at h
        split at h
        · cases h
        · split at h
          · cases h
          · split at h
            · cases h; simp
            · split at h <;> cases h; simp

    theorem splitFrom_eq (shell : Shell) (q : Quote) (part : List Char) (done : List (List Char)) (l : List Char) :
        splitFrom shell q part done l = (parts shell q l).map (attach part done) := by
      induction l generalizing q part done with
      | nil => simp only [splitFrom, parts]; split <;> simp [attach]
      | cons c rest ih =>
        simp only [splitFrom, parts]
        split
        · rfl
        · cases h : parts shell (next shell q c) rest with
          | none => split <;> simp [ih, h]
          | some ps =>
            cases ps with
            | nil => exact absurd rfl (parts_ne_nil h)
            | cons p ps => split <;> simp [ih, h, attach]

    theorem split_eq (shell : Shell) (l : List Char) : split shell l = parts shell (.plain true) l := by
      rw [split, splitFrom_eq]
      cases h : parts shell (.plain true) l with
      | none => rfl
      | some ps =>
        cases ps with
        | nil => exact absurd rfl (parts_ne_nil h)
        | cons p ps => simp [attach]

    theorem parts_nothing_hidden {shell : Shell} {q : Quote} {l : List Char} {ps : List (List Char)}
        (h : parts shell q l = some ps) {before after : List Char} {c : Char}
        (e : l = before ++ c :: after) : hides shell (before.foldl (next shell) q) c after = false := by
      induction before generalizing q l ps with
      | nil =>
        subst e
        simp only [List.nil_append, parts] at h
        split at h
        · cases h
        · rename_i hidden; simpa using hidden
      | cons b before ih =>
        subst e
        simp only [List.cons_append, parts] at h
        split at h
        · cases h
        · split at h
          · cases h
          · rename_i heq; exact ih heq rfl

    /-- In a line that is accepted, nothing runs or hides a command. -/
    theorem split_nothing_hidden {shell : Shell} {line : List Char} {ps : List (List Char)}
        (h : split shell line = some ps) {before after : List Char} {c : Char}
        (e : line = before ++ c :: after) : hides shell (quoteAfter shell before) c after = false :=
      parts_nothing_hidden (split_eq shell line ▸ h) e

    theorem next_of_separates {shell : Shell} {q : Quote} {c : Char}
        (h : separates shell q c = true) : next shell q c = .plain true := by
      cases q <;> simp only [separates, beq_iff_eq, Bool.false_eq_true] at h
      · cases shell <;> simp only [isSeparator, Bool.or_eq_true, beq_iff_eq] at h
        · rcases h with ((rfl | rfl) | rfl) | rfl <;> rfl
        · rcases h with rfl | rfl <;> rfl
      · subst h; cases shell <;> rfl

    theorem parts_single_commands {shell : Shell} {q : Quote} {l : List Char} {ps : List (List Char)}
        (h : parts shell q l = some ps) :
        (∀ p rest, ps = p :: rest → ∀ before after c, p = before ++ c :: after →
          separates shell (before.foldl (next shell) q) c = false) ∧
        (∀ p ∈ ps.tail, ∀ before after c, p = before ++ c :: after →
          separates shell (quoteAfter shell before) c = false) := by
      induction l generalizing q ps with
      | nil =>
        simp only [parts] at h
        split at h <;> cases h
        simp
      | cons d rest ih =>
        simp only [parts] at h
        split at h
        · cases h
        · split at h
          · cases h
          · rename_i qs heq
            have ⟨first, others⟩ := ih heq
            split at h
            · rename_i sep
              cases h
              refine ⟨by simp, ?_⟩
              intro p hp before after c e
              cases qs with
              | nil => simp at hp
              | cons r rs =>
                rcases List.mem_cons.1 hp with rfl | hp
                · have := first _ _ rfl before after c e
                  rwa [next_of_separates sep] at this
                · exact others p hp before after c e
            · rename_i sep
              split at h
              · cases h
              · rename_i r rs
                cases h
                refine ⟨?_, others⟩
                intro p rest' e before after c e'
                cases e
                cases before with
                | nil => simp only [List.nil_append, List.cons.injEq] at e'; simpa [e'.1] using sep
                | cons b before =>
                  simp only [List.cons_append, List.cons.injEq] at e'
                  have := first r _ rfl before after c e'.2
                  rwa [e'.1] at this

    /-- Each part is a single command: nothing in it ends a command. -/
    theorem split_single_commands {shell : Shell} {line : List Char} {ps : List (List Char)}
        (h : split shell line = some ps) {p : List Char} (hp : p ∈ ps) {before after : List Char} {c : Char}
        (e : p = before ++ c :: after) : separates shell (quoteAfter shell before) c = false := by
      have ⟨first, others⟩ := parts_single_commands (split_eq shell line ▸ h)
      cases ps with
      | nil => cases hp
      | cons q qs =>
        rcases List.mem_cons.1 hp with rfl | hp
        · exact first _ _ rfl before after c e
        · exact others p hp before after c e

    /-- A separator, or the end of a comment. -/
    def ends (shell : Shell) (c : Char) : Bool := isSeparator shell c || c == '\n'

    theorem parts_complete {shell : Shell} {q : Quote} {line : List Char} {ps : List (List Char)}
        (h : parts shell q line = some ps) :
        ∃ separators : List Char, separators.length + 1 = ps.length ∧
          (∀ s ∈ separators, ends shell s = true) ∧ weave ps separators = line := by
      induction line generalizing q ps with
      | nil =>
        simp only [parts] at h
        split at h <;> cases h
        exact ⟨[], by simp [weave]⟩
      | cons c rest ih =>
        simp only [parts] at h
        split at h
        · cases h
        · split at h
          · cases h
          · rename_i qs heq
            have ⟨ss, len, all, eq⟩ := ih heq
            split at h
            · rename_i sep
              cases h
              refine ⟨c :: ss, by simp [len], ?_, by simp [weave, eq]⟩
              intro s hs
              rcases List.mem_cons.1 hs with rfl | hs
              · cases q <;> simp_all [separates, ends]
              · exact all s hs
            · split at h
              · cases h
              · cases h
                refine ⟨ss, by simpa using len, all, ?_⟩
                cases ss <;> simp_all [weave]

    /-- Nothing gets lost: the parts and the separators between them are the line. -/
    theorem split_complete {shell : Shell} {line : List Char} {ps : List (List Char)} (h : split shell line = some ps) :
        ∃ separators : List Char, separators.length + 1 = ps.length ∧
          (∀ s ∈ separators, ends shell s = true) ∧ weave ps separators = line := by
      rw [split_eq] at h
      exact parts_complete h

    /-- All that may be a command in a line that `split` refuses, for the rules that
        forbid: it also breaks where something is hidden, and accepts open quotes.
        A carriage return only confuses who reads the line; no shell breaks there. -/
    def piecesFrom (shell : Shell) (q : Quote) (part : List Char) (done : List (List Char)) :
        List Char → List (List Char)
      | [] => (part.reverse :: done).reverse
      | c :: rest =>
        if hides shell q c rest && c != '\r' || separates shell q c then
          piecesFrom shell (next shell q c) [] (part.reverse :: done) rest
        else piecesFrom shell (next shell q c) (c :: part) done rest

    /-- What Unicode calls white space. -/
    def isSpace (c : Char) : Bool :=
      let n := c.toNat
      9 ≤ n && n ≤ 13 || n == 32 || n == 0x85 || n == 0xA0 || n == 0x1680 ||
        0x2000 ≤ n && n ≤ 0x200A || n == 0x2028 || n == 0x2029 || n == 0x202F ||
        n == 0x205F || n == 0x3000

    def trim (part : List Char) : List Char :=
      ((part.dropWhile isSpace).reverse.dropWhile isSpace).reverse

    /-- The parts without the space around them and without the empty ones. -/
    def texts (parts : List (List Char)) : List String :=
      ((parts.map trim).filter (fun part => !part.isEmpty)).map String.ofList

    /-- The commands of a line, or `none` if there is no command or the line does more
        than run commands one after another. -/
    def commandsIn (shell : Shell) (line : String) : Option (List String) :=
      match split shell line.toList with
      | none => none
      | some parts => if (texts parts).isEmpty then none else some (texts parts)

    /-- The commands that every one of the shells reads in the line. -/
    def commands (cmdToo : Bool) (line : String) : Option (List String) :=
      match commandsIn .posix line with
      | none => none
      | some found =>
        if !cmdToo || commandsIn .cmd line == some found then some found else none

    /-- What a line may run, whichever of the shells reads it: the line itself and
        everything that looks like a command. Only for the rules that forbid. -/
    def suspects (cmdToo : Bool) (line : String) : List String :=
      let pieces := fun shell =>
        texts ((piecesFrom shell (.plain true) [] [] line.toList).map (·.dropWhile (· == '(')))
      line :: pieces .posix ++ (if cmdToo then pieces .cmd else [])

    /-- An accepted line is accepted by the split of each shell, with the same commands. -/
    theorem commands_of_every_shell {cmdToo : Bool} {line : String} {found : List String}
        (h : commands cmdToo line = some found) :
        found ≠ [] ∧ (∃ ps, split .posix line.toList = some ps ∧ texts ps = found) ∧
          (cmdToo = true → ∃ ps, split .cmd line.toList = some ps ∧ texts ps = found) := by
      have read : ∀ shell, commandsIn shell line = some found →
          found ≠ [] ∧ ∃ ps, split shell line.toList = some ps ∧ texts ps = found := by
        intro shell h
        simp only [commandsIn] at h
        split at h
        · cases h
        · rename_i ps heq
          split at h
          · cases h
          · rename_i full
            cases h
            exact ⟨by simpa using full, ps, heq, rfl⟩
      simp only [commands] at h
      split at h
      · cases h
      · rename_i heq
        split at h
        · rename_i both
          cases h
          refine ⟨(read _ heq).1, (read _ heq).2, ?_⟩
          intro c
          simp [c] at both
          exact (read _ both).2
        · cases h

    inductive Mode where
      | ask | autoEdit | plan | yolo

    inductive Kind where
      /-- Reads the workspace. -/
      | read
      /-- Changes files. -/
      | write
      /-- Runs programs. -/
      | command
      /-- Sends a request out. -/
      | network
      /-- Changes nothing. -/
      | interaction
      /-- Changes the settings themselves. -/
      | settings
      /-- A tool of another program. -/
      | external

    inductive Confirm where
      | always | withSecrets | never

    inductive Decision where
      | allow | ask | deny

    /-- What the rules of the user say about one subject. -/
    structure Verdict where
      denied : Bool
      asked : Bool
      allowed : Bool

    /-- A call of a tool. `plain`: the subjects are all that it does. -/
    structure Call where
      kind : Kind
      plain : Bool
      /-- One for every subject: a command, a path, an address. -/
      verdicts : List Verdict
      /-- Uses a path outside the working folders. -/
      outside : Bool
      secret : Bool
      /-- Comes after something was read from outside. -/
      afterExternal : Bool
      /-- The user said not to ask about this tool again. -/
      approved : Bool
      trusted : Bool

    def allAllowed (call : Call) : Bool :=
      call.plain && !call.verdicts.isEmpty && call.verdicts.all (·.allowed)

    /-- What happens when no rule and no danger decides. -/
    def byDefault (mode : Mode) (confirm : Confirm) (call : Call) : Decision :=
      match call.kind, mode with
      | .settings, _ => .ask
      | .read, _ => .allow
      | .interaction, _ => .allow
      | _, .yolo => .allow
      | .write, .autoEdit => .allow
      | .write, _ => .ask
      | .command, _ => .ask
      | .network, _ =>
        match confirm with
        | .never => .allow
        | .withSecrets => if call.secret then .ask else .allow
        | .always => .ask
      | .external, _ => if call.trusted then .allow else .ask

    def isYolo : Mode → Bool
      | .yolo => true
      | _ => false

    def isPlan : Mode → Bool
      | .plan => true
      | _ => false

    def isCommand : Kind → Bool
      | .command => true
      | _ => false

    def isWrite : Kind → Bool
      | .write => true
      | _ => false

    def isSettings : Kind → Bool
      | .settings => true
      | _ => false

    def isNetwork : Kind → Bool
      | .network => true
      | _ => false

    /-- Whether a call runs, asks the user, or is refused. -/
    def judge (mode : Mode) (confirm : Confirm) (call : Call) : Decision :=
      if call.verdicts.any (·.denied) then .deny
      else if isSettings call.kind then .ask
      else if isPlan mode && (isWrite call.kind || isCommand call.kind && !allAllowed call) then .deny
      else if call.verdicts.any (·.asked) then .ask
      else if !isYolo mode && (isCommand call.kind && (call.secret || call.afterExternal) ||
          call.outside && !isNetwork call.kind) then .ask
      else if allAllowed call || !isCommand call.kind && call.approved then .allow
      else byDefault mode confirm call

    /-- A deny rule always wins, in every mode. -/
    theorem deny_wins (mode : Mode) (confirm : Confirm) (call : Call) {v : Verdict}
        (h : v ∈ call.verdicts) (denied : v.denied = true) : judge mode confirm call = .deny := by
      have : call.verdicts.any (·.denied) = true := List.any_eq_true.2 ⟨v, h, denied⟩
      simp [judge, this]

    /-- Outside the mode that asks nothing, a command runs without a question only if
        an allow rule covers each of its parts, no part is hidden, it carries no
        secret, stays inside the folders and follows nothing from outside. -/
    theorem allowed_command {mode : Mode} {confirm : Confirm} {call : Call}
        (command : call.kind = .command) (m : isYolo mode = false)
        (h : judge mode confirm call = .allow) :
        call.plain = true ∧ call.verdicts ≠ [] ∧
          (∀ v ∈ call.verdicts, v.allowed = true ∧ v.denied = false ∧ v.asked = false) ∧
          call.secret = false ∧ call.afterExternal = false ∧ call.outside = false := by
      obtain ⟨kind, plain, verdicts, outside, secret, afterExternal, approved, trusted⟩ := call
      cases command
      simp only [judge, isSettings, isWrite, isCommand, isNetwork, m, allAllowed] at h
      split at h
      · cases h
      · rename_i denied
        split at h
        · cases h
        · split at h
          · cases h
          · split at h
            · cases h
            · rename_i asked
              split at h
              · cases h
              · rename_i danger
                simp only [Bool.not_true, Bool.false_and, Bool.or_false] at h
                by_cases all : (plain && !verdicts.isEmpty && verdicts.all fun v => v.allowed) = true
                · simp at denied asked danger all
                  refine ⟨all.1.1, all.1.2, fun v hv => ⟨all.2 v hv, ?_, ?_⟩,
                    danger.1.1, danger.1.2, danger.2⟩
                  · simpa using denied v hv
                  · simpa using asked v hv
                · rw [ite_eq_right all] at h
                  cases mode <;> simp [byDefault, isYolo] at h m

    /-- Changing the settings always needs a person. -/
    theorem settings_never_run (mode : Mode) (confirm : Confirm) {call : Call}
        (h : call.kind = .settings) : judge mode confirm call ≠ .allow := by
      simp only [judge, h, isSettings]
      split <;> simp

    /-- Nothing is written in plan mode, whatever the rules say. -/
    theorem plan_never_writes (confirm : Confirm) {call : Call} (h : call.kind = .write) :
        judge .plan confirm call = .deny := by
      simp [judge, h, isSettings, isPlan, isWrite]
    "#
}
