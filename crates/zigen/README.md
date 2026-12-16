# zigen

zigen is the key system [ae](https://github.com/alton-systems/ae) uses
by default. Each key is a root with one meaning, and keys combine into
actions: `d` is "delete" and `;` is "right", so `d ;` deletes the
character to the right. Whoever knows the roots can read a combination
they have never seen.

## The name

字根 (zìgēn) means "character root": 字 is "character", 根 is "root".
Chinese characters are built from smaller parts that carry a meaning.
好, "good", is 女, "woman", plus 子, "child".

The term comes from Wubi, an input method that types Chinese by shape.
In Wubi each key holds roots, and typing a few of them in order
produces a character. Here each key *is* a root, and typing a few of
them in order produces an action.

## What is in here

zigen is data, with no logic:

| File | What it is |
|---|---|
| [`SPEC.md`](SPEC.md) | the specification: the idea, the rules and every key |
| [`keymap/default.toml`](keymap/default.toml) | the keymap that implements it |
| [`keymap/groups.toml`](keymap/groups.toml) | the areas the command palette groups commands by |

The crate only hands out the two TOML files, as `zigen::KEYMAP` and
`zigen::GROUPS`. ae's key machine (`ae-keys`) reads them and does the
rest: states, prefixes, verbs, units, hints and keyboard layouts. A
user's own `keymap.toml` goes on top.

To change a key, start from `SPEC.md` (§9 says how).

zigen lives in ae's repository for now, and will move to its own.
