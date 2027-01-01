# Code Style

Use these rules for the order of Rust declarations. Sort by name within each group. Keep attributes and documentation
attached to the declaration they describe. Preserve behavior before sorting.

`mise run format` sets the layout inside a line and the import groups. No task checks the rules here.

## Files

Never create a `mod.rs` file. Put a module `foo` with children in `foo.rs` beside a `foo/` folder.

Order each file as follows:

1. Module declarations (`mod`). Keep inline `#[cfg(test)] mod tests` last, and see Tests for the order inside it.
2. Imports and re-exports (`use` and `pub use`), following the project's import groups and export rules.
3. Constants and statics, alphabetically where behavior allows.
4. Types, including enums and structs, in one alphabetical group. Keep each type's implementations directly
    after its declaration, before the next type.
5. Free functions, public before private, alphabetically within each group.

Sort named struct fields, enum variants and named fields within variants alphabetically. Preserve positional
tuple fields. Keep traits and type aliases in the type group.

For each type, put inherent `impl` blocks first, then trait implementations alphabetically by trait name.
Sort implementations of the same trait by their type arguments, such as the source type in `From<Source>`.

Within an implementation, order functions in these groups, alphabetically within each group:

1. Public associated functions (no `self` receiver).
2. Private associated functions.
3. Public instance methods (a `self`, `&self` or `&mut self` receiver).
4. Private instance methods.

Put every item marked `#[cfg(test)]` (modules, constants, types and functions) after all other items, in the same
group order, with the inline `mod tests` last. An item marked `#[cfg(any(test, feature = "stand-in"))]`, alone or with a
platform, counts as one of these.

Treat restricted visibility such as `pub(crate)` and `pub(super)` as public for ordering. Do not change visibility
to satisfy these rules. Apply alphabetical order to trait method declarations where behavior allows.

## Tests

Write tests in spec style: nested groups name the subject, and each test reads as a sentence about it. Copy the
shape of the existing tests.

Put tests in an inline `#[cfg(test)] mod tests` at the end of the file. Nest them:

1. `mod tests` holds shared fixtures: constants, types and helper functions.
2. Inside it, one module per type or free function under test, named in snake case (`mod settings`).
3. Inside a type's module, one module per method or trait (`mod with_host`, `mod from_str`).
4. Leaf modules hold the `#[test]` functions, named `it_...` so they read against their module
    (`with_host::it_allows_this_machine_once`).

Every module imports `use super::*;`, in the place the formatter's import groups put it. Import
`pretty_assertions::assert_eq` in each leaf module that calls `assert_eq!`, never in the top `mod tests`, where it makes
nested glob imports ambiguous. Never write a flat `mod tests` of long test names.

Inside a test module, put imports first, then fixtures in the usual order (constants, types, helper functions),
then child modules, then `#[test]` functions. This replaces the modules-first rule for test modules only. Sort
child modules and test functions alphabetically.

No test may sleep, and neither may its helpers, stand-ins and scripts. Wait for the event itself: a message, the end
of a process, or a step of a stopped clock with `tokio::time::advance`. A limit may only end a hang. Do not hide a
sleep in a loop that polls, or behind `interval`, `park_timeout` or a short limit.

The tests of the desktop app's screens live in `crates/desktop/src/tests/`, one file for each subject, and a test that
starts a built program lives in the `tests/` folder of its crate. Both name each test `it_...` and follow the order
above.

## Behavior-Sensitive Order

Keep the required order when sorting would change behavior or a public contract. Examples include:

- Clap fields or variants whose order controls positional arguments or help output.
- Enum values, derived ordering, serialization, field layout or drop order that depends on declaration order.
- Initialization dependencies, and statics that read one another.
- Macro definitions or invocations whose position affects scope or expansion.

Use the exception only for the declarations whose order matters; sort the rest. Do not change values, attributes,
APIs or runtime logic to make alphabetization possible. Explain any exception in the commit message, with the
behavior it preserves. Existing unsorted code alone is not an exception.

## When to apply it

Check the order of each declaration you add or change before you commit. A passing formatter or linter does not prove
that the code follows this guide.

Two orders are exceptions, and stay as they are. The app uses `Metric` as an index. The `Lab` structs of some tests put
`_runtime` last, since Rust drops fields in the order of their declaration.

A commit that only sorts old code changes nothing else.
