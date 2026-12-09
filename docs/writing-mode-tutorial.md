# Writing mode: a tutorial

`writing-mode` is for writing prose with nothing else on the screen. The
text is a column in the middle of the window, with the lines broken between
words and an empty margin on each side. It is like Olivetti in Emacs.

Only how the text is shown changes. The file keeps its own lines, and so do
undo, search and the kill ring. You can turn the mode on and off at any time.

## 1. Try it

Open a file of prose, for example a Markdown file, and type:

```
M-x writing-mode
```

The text moves to the middle of the window. Long lines break between words.
Line numbers are not shown. Type `M-x writing-mode` again to turn it off.

The mode is for one buffer. Other buffers stay as they were.

## 2. Choose the width

The option `writing-width` says how many columns wide the column is. It is
66 where nothing says. Most books use 60 to 72.

Try it with `M-:`, and then turn the mode off and on to see the new width:

```scheme
(set-option! 'writing-width 72)
```

To set the width for one buffer only, use `set-local!`:

```scheme
(set-local! 'writing-width 50)
```

A window that is narrower than the column shows text in all of its width.
If you make the window wider again, the column goes back to the middle.

## 3. Turn it on for the files that you write

Put this in your init file to turn the mode on for all Markdown files:

```scheme
(add-hook! 'markdown-mode-hook (lambda () (enable-mode! 'writing-mode)))
```

You can do the same for `org-mode-hook` or `text-mode-hook`.

## 4. Typewriter scrolling

Set `writing-typewriter` to `#t` and point stays in the middle row of the
window. The text moves up as you write, and your eyes stay still.

```scheme
(set-option! 'writing-typewriter #t)
```

Move down a few lines with `C-n` and look at the cursor: it does not leave
the middle row. Near the start of the buffer, the first lines stay where
they are until there is enough text above point.

## 5. Prose helpers

Set `writing-prose-helpers` to `#t` for three more things:

```scheme
(set-option! 'writing-prose-helpers #t)
```

- **Word count.** The mode line shows how many words the buffer has. The
  count is made again only when the text has changed.
- **Curly punctuation.** In the mode, these keys type the typographic marks:

  | You type | You get | Where                                         |
  |----------|---------|-----------------------------------------------|
  | `"`      | `“` `”` | `“` after a space, a bracket or at the start  |
  | `'`      | `‘` `’` | `’` is also the apostrophe, as in `it’s`      |
  | `--`     | `—`     | the second hyphen turns the first into a dash |

  To get a straight quote or two hyphens, turn the option off. You can also
  undo with `C-/`.
- **Spelling.** `spell-mode` marks the words that the dictionaries do not
  know. `M-$` corrects the nearest one. See the top of
  `runtime/lib/spell.scm`.

With the option off, `"`, `'` and `-` insert what they say.

## 6. All of it in the init file

`examples/init.scm` has this section:

```scheme
(set-option! 'writing-width 66)
(set-option! 'writing-typewriter #t)
(set-option! 'writing-prose-helpers #t)
```

## If something looks wrong

- **The text does not move to the middle.** Check that the mode is on:
  `(minor-mode-enabled? 'writing-mode)` in `M-:` says `#t`.
- **The column is too wide or too narrow.** `(option 'writing-width)` says
  what the width is. A buffer can have its own value from `set-local!`.
- **The quotes are straight.** Check `(option 'writing-prose-helpers)`.

## Where it is written

| What                          | Where                                  |
|-------------------------------|----------------------------------------|
| The margin and the layout     | `text_area` in `crates/amacs-core/src/redisplay.rs` |
| The mode, options and keys    | `runtime/lib/writing.scm`              |
| Tests                         | `crates/amacs-script/tests/writing.rs` |

The margin is in Rust because drawing, scrolling and the column of point
must all agree on it. The rest is Scheme, and you can change it in a running
editor: edit `runtime/lib/writing.scm` and use `load`. See
`docs/extending.md` for more.
