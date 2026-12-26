# Extending the editor in Scheme

Everything here can be done in a running editor, from the init file, with
`M-:`, or from outside with `amacsclient --eval`. Nothing needs a rebuild.
`(describe 'name)` and `(apropos "part")` say what there is; `docs/scheme.md`
describes the language.

`runtime/lib/avy.scm` is a whole feature written this way, and a model for
others: jumping to places on screen by label, in 200 lines.

A file of code can keep its helpers to itself by starting with
`(module name (export ...))`; see "Modules" in `docs/scheme.md`. Its
commands, options and modes are public all the same.

## Commands

```scheme
(define-command (insert-date)
  "Insert today's date."
  (insert (format-current-time "%Y-%m-%d")))
(global-set-key "C-c d" 'insert-date)
```

The string is the command's documentation, and its first sentence is what
the user sees of it: `M-x` shows it beside the name, and `C-h m`, or `?` in a
buffer that is not typed into, shows it beside the keys of the command. So
the first sentence says what the command does, alone, in the words of
[ASD-STE100](https://www.asd-ste100.org): one instruction, in the active
voice and the present tense, short, with the words that the rest of the
editor uses. `Delete the marked files, after asking.`, not `This will
cause the files that have been marked to be deleted`. More lines can say
the rest. The keys are not named in it: they are read from the keymaps
(`(keymap-bindings 'dired-mode)`, `(command-keys 'find-file)`), so help
stays right when a key is bound to something else.

A major mode of a buffer that is not typed into takes `special-mode` as its
parent, which makes the buffer read-only and gives it `?` and `h` for that
help. A buffer that is then given a mode that is not derived from
`special-mode` can be typed into again:

```scheme
(define-major-mode score-mode special-mode "Scores"
  "Major mode of the list of scores.")
```

A command defined with the name of a built-in one replaces it, for keys and
`M-x` alike; `(call-built-in-command 'name)` still runs the original.
`(call-command 'name)` runs any command.

Advice changes a command without replacing it, whoever defined it:

```scheme
(add-advice! 'save-buffer 'before 'tidy (lambda () (message "saving")))
(add-advice! 'kill-buffer 'around 'ask
  (lambda (next) (when (y-or-n? "Really kill it? ") (next))))
(remove-advice! 'kill-buffer 'ask)
```

A keymap can have a default: `(define-key 'term-mode #t 'term-send-key)`
runs the command for any single key that no active keymap binds, and
`(last-key)` tells the command which key it was. Keys that the global map
binds, such as `C-x C-f` and `M-x`, keep working; a mode that wants one of
them binds it outright. A mode that binds `"<paste>"` gets pasted text
through `(last-paste)` instead of having it inserted. A mode that binds
`"<drop>"` gets the files that another program drops on its window, as a
list of names from `(last-drop)`; text that is dropped is for
`"<drop-text>"` and `(last-drop-text)`, and unless a mode binds that, it is
inserted where it is dropped. While a drag is over a window, the window is
selected, and no longer when the drag leaves; `"<drop-hover>"` is run then
for files and `"<drop-text-hover>"` for text, which a mode binds to show
where the drop would go, as a listing does. `(window-width)` and
`(window-height)` are the size of the text area of a window.

A command gets its prefix argument from `(prefix-arg)`, also when it is
run with `M-x`. Keys are typed from code with `(execute-kbd-macro "C-a -
SPC C-n")`, once the running code has returned and each key when the
commands of the one before are done; `(last-kbd-macro)` is the macro last
defined, as such a string. `runtime/lib/simple.scm` holds the small
commands of Emacs and is a place to look for how one is written.

Regular expressions are those of Rust's `regex` crate, with `^` and `$`
at the starts and ends of lines. `(regexp-search regexp string [start])`
is a list of `(start end)` for the match and each of its groups, or `#f`;
`(regexp-replace regexp string replacement)` is a list of the new string
and the number of matches, with `\&` and `\1` in the replacement for what
matched and what a group matched; in a string of Scheme a backslash is
written twice, `"\\1"`.

## Hooks

`(add-hook! 'name procedure)` and `(remove-hook! 'name procedure)`. The
editor runs `pre-command-hook` and `post-command-hook` around every command,
`find-file-hook` when a file is first visited, `before-save-hook` and
`after-save-hook` around the writing of a buffer to its file,
`kill-buffer-hook` after a buffer is killed, with its name,
`change-major-mode-hook` in a buffer that was given another major mode,
which has taken away the options that the buffer had for itself and left
its minor modes on,
`pointer-move-hook` when the pointer has come to another cell of a window
of the system with no button held,
`window-size-change-hook` when the text area of a window changes size or
comes to show another buffer, `after-make-frame-hook` when a client has
opened a window or a terminal on the editor, with that frame the current
one, `term-directory-hook` when the program in a
terminal has changed directory, with the buffer's name and the directory,
`crypt-backend-hook` when a way to encrypt was defined, with its name,
and a hook named after each mode when the mode is switched.

The functions of `before-save-hook` run in the buffer that is about to be
saved, and what they change is written. They run before the formatter of
`format-on-save!`. One that fails is reported and the buffer is saved all
the same:

```scheme
(define (ensure-final-newline)
  "End the text of the buffer with a line break."
  (let ((end (point-max)))
    (unless (or (= end 0) (equal? (buffer-substring (- end 1) end) "\n"))
      (save-excursion (goto-char end) (insert "\n")))))
(add-hook! 'before-save-hook ensure-final-newline)
```

## Buffers and windows

The primitives act on the current buffer: `point`, `goto-char`, `insert`,
`delete-region`, `buffer-substring` and so on. Positions count chars from 0.

```scheme
(with-current-buffer "notes.txt" (goto-char (point-max)) (insert "more\n"))
(save-excursion (goto-char 0) (insert ";; header\n"))
(with-selected-window (cadr (window-list)) (buffer-name))
```

A buffer can be narrowed to a part of its text with `(narrow-to-region
start end)`; `(point-min)` and `(point-max)` are then the ends of that
part, and commands see, change and show only it until `(widen)`.
Positions still count from the start of the whole text, and
`(buffer-string)` is still all of it, so that a place in the string is
the same place in the buffer. `save-restriction` puts the narrowing back as
it was after its body, which may widen to reach the rest:

```scheme
(save-restriction (widen) (goto-char (point-max)) (insert "a last line\n"))
```

A position is a number and stays where it is when text is inserted
before it. A marker is a place that moves with the text: `(point-marker)`
makes one at point, `(copy-marker pos)` at a position or at another
marker, and `(marker-position m)` says where it is now. Text inserted
exactly at a marker goes after it, or before it for one made with
`(copy-marker pos #t)`. Wherever a primitive takes a position, a marker
in the current buffer does too. `(set-marker! m pos)` moves one, to
another buffer if a third argument names it, and `(marker-buffer m)`
says which it is in; both of these give `#f` when the buffer is killed.
A marker that the editor kept and gives back, as the value of an option
that it was put in, is the same marker and is `equal?` to it, though not
`eq?`. A marker that nothing holds any longer is let go of by the editor.

```scheme
(define last-place (point-marker))
(goto-char 0)
(insert ";; header\n")
(goto-char last-place)   ; the same place in the text, ten chars on
```

`(syntax-nodes-at pos)` gives the named nodes of the syntax tree around a
position, innermost first, as lists of the kind, the start and the end;
`(definition-at pos)` the definition among them.

Buffers are named by strings and windows by numbers: `(window-list)`,
`(selected-window)`, `(select-window w)`, `(window-buffer w)`,
`(window-start w)`, `(window-end w)`, `(window-point w)`. `(window-list)`
is about the current frame, but a window's number is good in any:
`(window-live? w)` says whether it is still there, and
`with-selected-window` reaches a window of another frame, which code that
runs for a program rather than for a key may need. Such code does not know
which frame is current when it runs: `(buffer-windows name)` gives the
windows that show a buffer in every frame.

## Waiting without blocking

A command that needs something that takes time waits for it, and the editor
goes on working meanwhile. Each of these returns when the thing is there:

| | |
|---|---|
| `(read-string "Prompt: ")`, `(completing-read "Prompt: " candidates)`, `(y-or-n? "Question? ")` | Ask in the minibuffer |
| `(read-key "Prompt: ")`, `(read-char "Prompt: ")` | The next key, as `"a"`, `"C-x"`, `"RET"` |
| `(read-passwd "Password: ")` | A secret: shown as stars, in no history, seen by no hook |
| `(sleep-for 200)` | Milliseconds |
| `(run-process "git" '("status" "--short"))` | A list of exit status, standard output, standard error |
| `(process-lines "git" "branch")` | The lines a program wrote; an error if it failed |

If the user quits with `C-g` while a command waits, the command is left the
way an error leaves it: `unwind-protect` and `dynamic-wind` clean up, and
`guard` does not see it.

While a command waits for a program, what is typed waits too, and is
handled when the command has gone on: it was typed for the question that
the command then asks or the buffer that it then shows, as `c c` in the git
buffer is for the menu that the first `c` brings up once git has answered.
`C-g` stops the waiting; the command is left and what was typed for it is
dropped. This holds for commands only, not for hooks, timers or code that
is evaluated as text. A command whose program takes long and that asks
nothing afterwards, as a push over the network, calls `(release-input!)`
first, and typing goes on meanwhile.

Code evaluated as text, with `M-:` or `amacsclient --eval`, can wait too. The
evaluation then answers at once, without a value, and the forms after the
one that waits run when the wait is over.

While code waits inside `with-current-buffer`, that buffer is the one on
screen in the selected window. A hook of a buffer runs in it, so a hook
that waits for a program, as the git gutter waits for `git diff` after a
save, hands the waiting to `(run-later thunk)`: the procedure runs once
the running code has returned to the editor, outside any buffer made
current for it.

## Programs that go on running

`run-process` waits for a program to end. A process made with
`make-process` goes on as long as it likes, and the editor hears from it as
it writes:

```scheme
(define p (make-process "shell" '("sh")
                        #:filter (lambda (p text) (message text))
                        #:sentinel (lambda (p status) (message "ended: " status))))
(process-send-string p "echo hello\n")
(process-send-eof p)
```

A program on a pseudo-terminal is started with `#:pty`, either `#t` or a
list of columns and rows; its screen then belongs in a terminal buffer,
which `runtime/lib/term.scm` builds. See the terminal in the README.

A process is a number. The keywords after the command are `#:filter`, a
procedure called with the process and the text its program writes, as it
writes it, on the editor's thread; `#:sentinel`, called with the process and
its exit status when it ends, after the filter has had all the output, with
`#f` for a status if a signal ended it; `#:buffer`, the name of a buffer the
process belongs to, into which the output goes when there is no filter, and
whose killing ends the process; `#:directory`, where to run; and
`#:environment`, variables to set over those of the directory's project, a
list of lists of a name and a value. `(process-live? p)`, `(process-exit-status p)`,
`(process-buffer p)`, `(get-buffer-process name)`, `(signal-process p 'int)`,
`(interrupt-process p)`, `(kill-process p)` and `(delete-process p)`, which
ends the program without word to the sentinel and forgets the process, do
what they say. `(process-list)` is every process not yet deleted, and
`M-x list-processes` shows them. Nothing waits for a process, so typing is
never held by one; every program still running is ended when the editor
exits.

## Programs that connect

Some programs do not run under the editor but connect to it, as the
extension of a web browser does. `make-websocket-server` listens for them
on a port of this machine, and the editor hears from each connection in
text messages:

```scheme
(define server
  (make-websocket-server 4001
    #:origins '("moz-extension://")
    #:open (lambda (connection origin) (message "connected: " origin))
    #:message (lambda (connection text)
               (websocket-send connection (string-append "got " text)))
    #:close (lambda (connection) (message "gone"))))
```

Servers and connections are numbers. The procedures are called on the
editor's thread, in the frame that was last used. `(websocket-send
connection text)` hands a message to a thread, so a program slow to read
does not hold the editor; `(websocket-close connection)` closes after what
was sent has gone out, and `(websocket-live? connection)` says whether it
is open. `(websocket-server-port server)` is the port, which with port 0
is one that was free; `(websocket-connections server)`,
`(websocket-server-list)` and `(delete-websocket-server server)` do what
they say. A server given `#:reply`, a text of JSON, answers a plain GET with
it, as some protocols want before the WebSocket;
`(set-websocket-server-reply! server text)` changes it.

The server listens to this machine only. That does not keep web pages
out: any page can ask the browser to connect to a port of the machine the
browser runs on. A browser says where the code that connects is from, its
origin, and `#:origins` lists what an origin must start with to be served.
A request with another origin is refused before it becomes a connection.
A program that is not a browser gives no origin and is served: it runs on
this machine as the user already.

`runtime/lib/ghost-text.scm`, the text fields of a web browser in buffers,
is a feature written on this. It also shows the pieces for keeping a
buffer and something outside the editor the same: `(buffer-tick)` is a
number that grows each time the text of a buffer changes, so equal ticks
mean the same text; `(string-difference old new)` says how much two texts
share at the start and at the end, so that only what differs is replaced;
`(make-buffer name)` makes a buffer without showing it and returns its
name; and `(char-index->utf16 string index)` and `(utf16->char-index
string index)` change between positions in chars and positions as
browsers and language servers count them.

## The pointer

What is done with the pointer becomes keys, bound like any others:

| Key | When |
|---|---|
| `<mouse-1>`, `<mouse-2>`, `<mouse-3>` | A button is pressed: the main one, the middle one, the one for menus |
| `<mouse-8>`, `<mouse-9>` | The buttons at the side of a mouse, for going back and forward |
| `<double-mouse-1>`, `<triple-mouse-1>` | It is pressed again in quick succession at the same place |
| `<motion-mouse-1>` | The pointer comes to another char cell with the button held |
| `<drag-mouse-1>` | The button is let go after the pointer has moved |
| `<click-mouse-1>` | The button was pressed once and is let go at the same place within the time of the `click-time` option, 450 ms: a click. It comes after the key of the press |

A press selects the window it is made in, and is looked up in the keymaps
of that window's buffer, with the modifiers that are held: `C-<mouse-1>`.
A press that is not bound with its modifiers or its number of clicks runs
what the plain press is bound to. Movement and letting go are looked up
without modifiers, in the buffer where the button went down.

The commands ask where things are:

```scheme
(define-command (report-press)
  "Say where the button was pressed."
  (message "Pressed at " (cadr (mouse-press-position))))
(define-key 'report-mode "<mouse-3>" 'report-press)
```

`(mouse-press-position)` is a list of the window and the position in its
buffer where the button went down, and `(mouse-position)` the same for
where the pointer is now, which can be in another window; either is `#f`
when there is none. `(mouse-modifiers)` lists what is held, of `control`,
`meta`, `shift` and `super`, also when the button is let go: that is how
the file manager tells copying from moving.

Everywhere, `<mouse-1>` is `mouse-set-point`, `S-<mouse-1>` is
`mouse-extend-region` and `<motion-mouse-1>` is `mouse-drag-region`. The
file manager binds them to its own commands; `runtime/lib/dired.scm`, from
"The pointer" on, is the model for dragging things.

## What is on screen

`(show-labels! '((window position "keys") ...) dim?)` draws key sequences over
places in windows, and `(hide-labels!)` removes them. `(avy-candidates match?)`
finds places on screen, `(avy-pick candidates)` lets the user choose one by
its label, and `(avy-jump candidates)` goes there.

## Pictures

`(add-image! position file)` shows the picture of a file under the line of a
position of the current buffer: a PNG, JPEG, WebP or GIF file on this host,
of which a picture that moves shows its first frame. The picture is no
text. It has rows of its own, which point is never on, and the window
scrolls through them row by row. It is as large as the file says, and no
larger than the rows and columns that the third and fourth arguments
give: 16 rows and the width of the window without them.

```scheme
(define first (add-image! (point) "~/pictures/plan.png"))
(add-image! (point) "chart.png" 8)      ; no more than 8 rows
(remove-image! first)
(clear-images!)
```

A picture stays with the char that it is at as the text around it changes,
and goes when that char is deleted or the text is replaced, so code that
writes a buffer anew adds its pictures anew. `(buffer-images)` lists them.

Only a frame that draws pictures shows them, which a window does and a
terminal does not: `(frame-draws-images?)`. In a terminal the picture takes
no rows, so the text has to say what is there. The file is read on a
thread, and a file that is no picture shows nothing; `*Messages*` says why.

`inline-images-mode` does this for the pictures that the text names:
`![text](file)` in Markdown and `[[file]]` in Org. Another mode joins with
a procedure that finds the names in its text:

```scheme
(define-image-finder 'my-mode
  (lambda () (image-links-matching "^image: (\\S+)$" 1)))
```

A picture can be looked at closely: at a size, which can be larger than
its own, and around a point of it. Its rows and columns then show the part
of it that they have room for.

```scheme
(set-image-view! id 0)           ; all of it, no larger than it is
(set-image-view! id 200)         ; twice its size, around the same point
(set-image-view! id 200 640 80)  ; around the pixel 640, 80 of the file
(set-image-view! id 200 #f 400)  ; as far across as it is, and 400 down
(image-view id)                  ; => (200.0 640 400 400 150 1920 1080)
(set-image-view! id #f)          ; only shown again
```

A point that is not given, across or down, stays where it is: where it is
drawn, or where it was asked for last if nothing was drawn since, and else
the middle of the picture. `image-view` gives what the frame last drawn
shows: the size in hundredths
of the picture's own, the point in the middle, the width and height of the
part that is seen, and those of the picture, in pixels of the file. It is
`#f` for a picture that is only shown or is not drawn. A
picture that is looked at is read with up to 8192 pixels to a side, where
one that is only shown is kept with 2048.

`(view-image file)` does all of this for the user: it shows a picture alone
in a buffer of `image-mode`, with keys to make it larger and smaller and to
move over it, and `find-file` of a picture comes there. `M-x
view-image-at-point` shows the picture of the line that point is on: the
one under the line, or the one that the line names. A mode whose pictures
are found otherwise says where they are, and has the command for nothing:

```scheme
(define-image-source 'my-mode
  (lambda () (my-picture-of-the-entry-at-point)))   ; a file name, or #f
(define-key 'my-mode "v" 'view-image-at-point)
```

`(define-file-viewer "image/png" view-image)` is how the files of a kind
come to a procedure that shows them, in place of the editor reading them
as text. The kind is the media type that `file-type` says from the start
of the file, so that a picture is one whatever it is called; the end of a
name, such as `".png"`, can be given in its place. A viewer shows a file
that is there: a name with no file yet is a new file, whatever it ends in.
`(file-viewer name)` gives the viewer of a file, or `#f`.
`runtime/lib/image-view.scm` is all of the viewer.

## Lines that are hidden

`(hide-lines! start end)` hides the lines of the current buffer that the
text between two positions touches; an end at the start of a line leaves
that line shown. The line before them shows a mark, in the face `fold`.
The text is not changed, and the first line of a buffer is never hidden.
`(show-lines! start end)` shows the hidden lines that start between two
positions, `(show-lines!)` all of them, and `(reveal! pos)` those around a
position. `(hidden? pos)` says whether a position is on a hidden line, and
`(hidden-ranges)` lists what is hidden, as pairs that `hide-lines!` takes.

Within a line, `hide-markup-mode` leaves out the chars that the language
of the buffer says are markup, on all lines but the one that point is on.
`org-indent-mode` draws the lines under a heading moved in, by the headings
that the language says there are, as far as the option `org-indent-step`
says. Both are decided where the text is coloured, in
`crates/amacs-treesit`, and not by code in Scheme: there is no procedure to
hide a stretch of a line or to indent one. A language with a grammar says
what its markup is in its query, beside its colours: a node captured as
`@conceal` is markup, and one captured as `@conceal.rest` is markup with
all that follows it in its parent. `queries/markdown-inline.scm` is the
example.

The option `body-width` makes the text of a buffer a column of so many
columns in the middle of its window, with the lines broken between words
and without line numbers; `#f`, which it is unless set, is text across the
window. The margin is made in `text_area` in
`crates/amacs-core/src/redisplay.rs`, so that drawing, scrolling and the
column of point all agree on it. A mode that wants a column gives it to its
buffer with `(set-local! 'body-width 66)` and takes it away with
`(kill-local! 'body-width)`, after which the buffer has the column that
holds everywhere again. Another major mode takes it away too: a minor mode
gives it again on `change-major-mode-hook`.
`writing-mode` is such a mode, in `runtime/lib/writing.scm`: it sets the
column to `writing-width` columns, and has the options `writing-typewriter`
and `writing-prose-helpers`.

Hidden lines stay hidden as the text changes, and can lie within one
another: showing the outer ones leaves the inner ones hidden. Motion steps
over them. A command that leaves point among them, as a jump to a line or
to an error does, shows the lines around point; code that jumps has
nothing to do for that.

## Headings

A mode whose text is under headings tells the library for outlines,
`runtime/lib/outline.scm`, how to find them:

```scheme
(define-outline 'markdown-mode
  #:headings markdown-headings   ; => ((position level text) ...)
  #:marker "#"                   ; a line starts with this once per level
  #:max-level 6)                 ; or #f
```

With that the mode can bind `outline-next-heading`, `outline-up-heading`,
`outline-goto-heading`, `outline-promote`, `outline-demote-subtree`,
`outline-move-subtree-up`, `outline-cycle` and the rest, as
`runtime/lib/markdown.scm` and `runtime/lib/org.scm` do. For code,
`(outline-headings)` lists the headings, `(outline-heading-at pos)` and
`(outline-current-heading pos)` find one, `(outline-subtree-end heading)`
says where what is under it ends, and `(outline-fold heading)`,
`(outline-unfold heading)` and `(outline-folded? heading)` fold it.

`(mode-lookup table)` is how such a library finds what a mode told it: the
entry of a hash table for the major mode or the nearest mode that it is
derived from. `(property-ref '(marker "#" max-level 6) 'marker)` reads a
list of keys and values.

## Links

`(open-link "https://example.org")` goes where a target leads, and
`(browse-url url)` hands an address to the program of the
`browse-url-program` option. A new kind of link is a name and a procedure
that is given the rest of the target:

```scheme
(define-link-type "ticket"
  (lambda (number)
    (browse-url (string-append "https://tickets.example.org/" number))))
```

After that `ticket:42` is followed in Org, `[[ticket:42]]`, and in
Markdown, `[the ticket](ticket:42)`. A mode says how its links are written
with `(define-links 'mode #:at-point procedure #:internal procedure)`:
`#:at-point` is given a position and returns `(start end target text)` or
`#f`, and `#:internal` is given a target that names a place in the buffer and
returns its position. A mode that lays its text out, as the one of a
message of mail does, knows all its links and gives `#:links` instead: a
procedure that returns them in their order, each `(start end target)`.
`(link-at)` is the link at point in any mode.

A mode says no more than that. How a link is followed is the same in every
buffer and is in `runtime/lib/links.scm`: `C-c C-o`, a click
(`<click-mouse-1>`) and the middle button are bound for all, the pointer is
a hand over what `link-at` finds, and `next-link` and `previous-link` go
from link to link. A mode of buffers that are only read calls
`(define-link-keys 'mode)` for `RET`, `TAB` and `S-TAB`.

## Tables and lists

`runtime/lib/prose.scm` has the tables and lists of Markdown and Org:
`table-align`, `table-next-cell`, `table-insert`, `list-item-newline`,
`list-item-toggle-checkbox`, and for code `(table-format lines)`,
`(table-bounds)` and `(list-item-parts line)`. A mode says how it writes
them with `(define-prose-style 'mode #:rule 'plus #:tick "[X]" #:star-items?
#f)`.

## Org

`runtime/lib/org.scm` is made to be added to.

- `(org-parse-heading "** TODO Write it :work:")` gives `(2 "TODO" "Write
  it" ("work"))`, and `(org-headings-in text)` the headings of a string:
  code that reads many files, as an agenda does, needs no buffer for them.
- `(org-element-at)` says what is at point: `(heading start level state
  title tags)`, `(block start end name rest)`, `(table start end)`, `(item
  ...)`, `(keyword start name value)` or `(paragraph start)`.
- `(define-org-action kind procedure)` gives `C-c C-c` more to do on a kind
  of element. The procedure is given the element and returns `#f` if it
  did nothing:

  ```scheme
  (define-org-action 'block
    (lambda (block)
      (and (equal? (cadddr block) "src")
           (begin (message "A block of " (list-ref block 4)) #t))))
  ```

- `runtime/lib/org-src.scm` is an example of that: it runs source blocks.
  `(org-src-header block)` gives the language and the keys of a block,
  `(org-src-code block)` its code and `(org-src-blocks)` the blocks of the
  buffer. The `org-src-programs` option says which program runs a language.
- `(org-capture-write file '("Inbox") "* TODO Call back")` puts an entry in
  a file of Org under a heading, whether the file is open or not, and
  `(org-capture-edit text path entry)` says where it would go in a string.
- `org-mode-hook` runs in every buffer of Org, and
  `(set-syntax-keywords! not-done done)` tells the colours which words are
  states of headings.

## Buffers that code writes

A feature that shows something of its own, as the file manager does, writes
a buffer and decorates it:

```scheme
(switch-to-buffer "*report*")
(%replace-buffer-text! "Name   Size\nalpha    12\n")
(add-face! 0 4 'dired-header)
(set-buffer-read-only! #t)
(set-buffer-directory! "~/src")
```

`%replace-buffer-text!` sets the whole text, read-only or not, without undo
history. `add-face!` lays a face over a stretch of text, which stays on that
text as the text around it changes; `clear-faces!` takes them away, and
`set-face!` defines new faces. Where the colours are not worth a face of
their own, as in the output of a program, `(add-span! 0 4 'fg "#ff0000"
'bg 'bg-dim 'bold #t)` lays them over the text directly, with the
attributes of `set-face!` and `inverse`; a span takes the place of the
spans under it, and `clear-spans!` takes them away. A major mode gives the buffer its keys:
`(define-major-mode report-mode #f "Report" "...")` and then
`(define-key 'report-mode "g" 'report-refresh)`. What the feature knows about
each of its buffers it keeps itself, in a hash table by buffer name. What it
has to say about a buffer in few words goes on the mode line after the
modes: `(set-mode-line-text! "[working]")`, and `#f` to take it away. What
is of no one buffer, as how much mail is not read, goes at the end of the
mode line of the selected window, whatever its buffer:
`(set-global-mode-line-text! 'mail "Mail 3")`. The name is of who says it,
so that each feature has a text of its own, and `#f` takes it away.

## Modes for files, and languages

Which mode a file opens in is said in three ways, and `(auto-mode name
[first-line])` gives the answer:

```scheme
(add-auto-mode! ".rasi" 'css-mode)           ; names that end so
(add-auto-mode! "Brewfile" 'ruby-mode)       ; that name, in any directory
(add-interpreter-mode! "fish" 'sh-mode)      ; #!/usr/bin/env fish
(add-auto-mode-function!                     ; anything else
 (lambda (file first-line)
   (and (string-search file "/etc/nginx/") 'conf-mode)))
```

A pattern that starts with a dot is the end of a name, any other a whole
name. The procedures are asked first, then whole names, then endings, then
the program of the first line; of two of a kind, the one added last
decides. A procedure returns `#f` to leave the choice to the others.

A mode for a language is `(define-language-mode name parent "Pretty"
"language" offset)`. The languages with grammars are part of the editor.
A format without one gets a language from rules:

```scheme
(define-rule-language "gitignore"
  #:comment "#"
  #:rules '(("^#.*" comment)
            ("\\\\." escape)
            ("^!" keyword)
            ("\\*\\*|[*?]" operator)
            ("\\[[^\\]]*\\]" regexp)))
(define-language-mode gitignore-mode conf-mode "Gitignore" "gitignore" 2)
(add-auto-mode! ".gitignore" 'gitignore-mode)
```

A rule is a regular expression and how to draw what it matches: a kind of
syntax for the whole match, or `(group kind)` lists, as in
`("^(\\w+)\\s*(=)" (1 property) (2 operator))`. The kinds are the names
of the faces of syntax: `comment`, `string`, `keyword`, `number`,
`constant`, `type`, `property`, `operator`, `function-name`, `builtin`,
`variable-name`, `preprocessor`, `heading`, `link`, `diff-added` and
`diff-removed` among them; `(syntax-at pos)` says the one at a position.

A line is read from its start. Of the rules, the one that matches first in
what is left of the line takes its match, the earlier of two that match at
the same place, and the reading goes on after it: a `#` in a string starts
no comment if a rule for strings comes to the string first. A rule with no
kind takes its match and draws nothing. No rule sees more than one line, so
what goes over several lines, such as the script of a recipe in a justfile,
is drawn line by line.

Evaluating a definition again, with `C-x C-e` or `load`, draws the buffers
of the language by the new rules at once, which is how rules are written:
with a file of the format beside them. `runtime/modes/conf.scm` has the
languages of this kind that come with the editor, and is the model. A block
of code in Markdown or Org that names such a language is drawn by its rules.

## Files

`(directory-entries dir)`, `(file-exists? name)`, `(file-directory? name)`,
`(make-directory name)`, `(delete-file name)`, `(rename-file from to)`,
`(read-file name)`, `(expand-file-name name)`, `(abbreviate-file-name name)`,
`(file-name-directory name)`, `(file-name-nondirectory name)`.
`(copy-file from to)` copies a file, or a directory with what is in it, and
`(move-file from to)` moves one where `rename-file` cannot; both work in the
background, so they do not hold the editor up.
`(start-copy from to)` and `(start-move from to)` start the same and return
at once with a promise: `(file-job-progress promise)` says how far the work
is, in bytes and files, `(cancel-file-job! promise)` stops it, and
`(await promise)` gives a list of `#t`, or of `#f` and what went wrong.
`(file-hash name "sha256")` is the hash of a file, computed on its host by
the program that the `file-hash-programs` option names for the algorithm.
`(read-file-name "Prompt: ")` and `(read-directory-name "Prompt: ")` ask for
names with completion. `read-directory-name` takes the input to start with
and then a list of suggestions, each a list of a directory and a few words
about it, which are listed before the completions until something is
typed: `(read-directory-name "Send to: " "~/" '(("~/Downloads/" "Downloads")))`.
`(history-entries 'kind)` is what was answered at prompts of a kind, the
newest first, and `(history-add! 'kind "answer")` adds to it; both are kept
from one run to the next.

All of these take the name of a file on another host as tramp writes it,
`/ssh:user@host:/path`. `(file-remote? name)` says whether a name is one,
`(file-remote-prefix name)` is the part that names the host, `/ssh:user@host:`,
and `(file-local-name name)` the path there. `(file-as-root name)` is the
name under which root reads the same file, through `sudo` on its host, and
`(file-remote-description name)` says a name in plain words, "Host evo.
Then user root. Path: /etc/nixos", or what to type if it is not whole.
Hints such as these are written in Simplified Technical English.
`(remote-places)` lists the hosts used before, the latest first, and
`(remote-hosts)` those that have a connection.

The methods that a remote name can use are a table that Scheme fills:
`(define-remote-method name #:command ... #:here ... )` defines one, and its
documentation lists the keys. `runtime/lib/remote.scm` defines `ssh`,
`sudo`, `podman` and `docker` with it. `(remote-method-names)` lists them,
`(file-remote-steps name)` takes a name apart into its steps, and
`(remote-command name)` is the command that the editor would run for a
name, which is the way to check a new method.

A prompt tells Scheme when its input changes: the functions of
`prompt-change-hook` are called with the kind of the prompt (`"file"`,
`"directory"`, `"string"`, ...) and the input. One of them can answer with
`(set-prompt-hint! input "A sentence.")`, which shows a row under the
input, and, for a prompt for file names, with `(set-prompt-offers! input
stage pattern candidates only?)`, which adds candidates for the last part
of the name; a candidate with a fourth part stands for that whole name
instead. The offers for remote names (`remote-name-offers`) are made
this way and can be advised or replaced. What takes long on another
host (listing, copying, moving, deleting) waits as `run-process` does,
while the editor goes on working.

A file of 4 MB or more is read while the editor goes on working, as one
on another host is, and `find-file` returns when it is there; what is
typed meanwhile waits for the file. A file is held in memory whole, so
the editor looks first:
`(find-file name)` is an error for a file that is not text, and for one
above the `large-file-threshold` option (megabytes; 50 unless changed, `#f`
for no limit) unless called as `(find-file name #t)`. `(file-text? name)`
and `(file-large? name)` say beforehand, from the start of the file and
its size, and `(file-size name)` gives the bytes. What a file is, its
start says and not its name: `(file-type name)` gives the media type of a
file that has the signature of a format, `"application/pdf"` or
`"image/png"`, and `#f` for one that has none, as most text. A file is
text if it has the signature of no format that is not text and no NUL
byte near its start. Both read regular files only, and are an error for
a directory, a pipe or a device. A buffer whose file is no text any more
is not read again, and that is said. What the editor should
not read, another program can show: `(start-process "xdg-open" (list
name))` starts a program and leaves it to itself, where `run-process`
waits for it to end.

A file whose bytes are not its text, as one that is encrypted or
compressed, is read and written by a handler. Which files are its files
is said by the end of their names, or by their media type, as
`"application/gzip"`, which is what `file-type` says from the start of a
file whatever its name. Of a file that both fit, the type decides. A key
with a slash that starts with neither a dot nor a slash is a media type,
and any other the end of a name, which may have a directory in it:
`"/vault.age"`. Only a file that is there has a type, so a handler that is
to make new files goes by the end of a name. A directory is no file of a
handler, whatever its name ends in:

```scheme
(define-file-handler ".gz"
  (lambda (path) (cadr (run-process "gzip" (list "-dc" path))))
  (lambda (path text) (run-process "sh" (list "-c" "gzip -c > \"$1\"" "sh" path) text)))
```

The first procedure gets the name and returns the text, the second gets the
name and the text and writes the file, and both may wait for a program.
Visiting, saving and `revert-buffer` then work as for any file, and the
mode is the one that the name asks for without the suffix of a handler, if
it ends in one. With a fourth
argument that is not `#f` the text is a secret. `(file-handler name)`
gives the handler of a file, or `#f`.

What a handler finds out when it reads a file and needs when it writes it
is kept with the buffer, as a note: the first procedure then returns a pair
of the text and the note, which is any value, and a second procedure that
takes three arguments gets the note as the third and returns the note from
then on. A new file has `#f` for its note, and so has a buffer that is
written to a file that it did not visit. `(file-handler-note)` reads the
note of the current buffer. It is gone with the buffer, where a table by
the names of files would not be:

```scheme
(define-file-handler ".gz"
  (lambda (path)
    (cons (cadr (run-process "gzip" (list "-dc" path)))
          (file-size path)))
  (lambda (path text was)
    (run-process "sh" (list "-c" "gzip -c > \"$1\"" "sh" path) text)
    (message "It was " (number->string (or was 0)) " bytes")
    (file-size path)))
```

## Secrets

A buffer whose `buffer-secret` option is set, with `(set-local!
'buffer-secret #t)` or by a file handler, holds a secret: it is not
auto-saved, has no undo history on disk, is in no list of files that were
visited, and its text is not given to language servers, formatters,
spelling or `M-|`. `(read-passwd prompt)` asks for one without showing it.
`(clipboard-set! text)` puts one on the system clipboard and not on the kill
ring, with the hint to clipboard managers not to keep it, and
`(clipboard-clear!)` takes it off again if it is still there. Other text
goes to the clipboard by way of the kill ring: `(kill-new text)` adds an
entry, which the clipboard is given when the command is over,
`(current-kill)` is the newest entry, `(kill-ring-entries)` all of them,
newest first and with what other programs copied, and `(kill-ring-remove!
index)` takes one off. `C-y` gives the secret while the clipboard holds it
and nothing was killed since, as a paste anywhere would; `(current-kill)`
does not, so that no code is handed a secret by the way.
`(run-after milliseconds thunk)` runs code later, as to clear the
clipboard, and `(cancel-timer! timer)` stops what it returned. `(random-bytes n)` gives numbers that are
fit for passwords, which those of `random` are not. `run-process` takes
environment variables as a fourth argument, a list of lists of a name and a
value, for programs such as `gpg` that are told where to look that way.

A program that may ask for a password is started with the variables that
`(askpass-environment who #:host host #:user user)` returns, as the
`#:environment` of `make-process` or the fourth argument of `run-process`.
`ssh`, `sudo -A` and git then ask through the editor: they run its helper
with their question, which is how they are made to ask (`SSH_ASKPASS`,
`SUDO_ASKPASS`, `GIT_ASKPASS`), and nothing that they write is watched.
The question is shown in the minibuffer of the frame that the program was
started from, after `who`, and the answer is typed hidden. `(askpass-done!
environment)` ends the permission when the program has ended. Only a
program that was started this way can ask. `runtime/lib/askpass.scm` is
the code, and `(askpass-answer who host user prompt kind before)` is where
an answer is found: the functions of the hook `askpass-functions` are
called first, with the same arguments, and the first that returns a string
has answered; then, for the first question of a program with a host,
`secret-get`; then the user. The option `askpass-variables` holds the
variables that lead programs to the helper. `kind` is what the program says of its
question, `confirm`, `none` or else `secret`, and the words of the
question are not read for more. Files on other hosts use this for `ssh`.
`(askpass-served?)` says whether anybody answers: not in a batch run.

A file whose name ends in `.gpg`, `.asc` or `.age` is an encrypted one,
and so is a file of any name that starts as what age writes, or as what gpg
writes as text: visiting it shows its plain text in a secret buffer, in the
mode that the name asks for without that suffix, and saving encrypts the
text again; `runtime/lib/crypt-file.scm` is the code. A file that was
written as text is written as text again. gpg's agent asks for a
passphrase or a PIN with its own pinentry program, or the editor asks in
the minibuffer if the `crypt-pinentry` option is `loopback`.

Who a file is written for is found out by finders, which are asked in turn
until one answers. The first is the convention of the password store: a
`.gpg-id` file (`.age-recipients` for age) in the directory or one above
names them, a line each. The second is that of agenix
(`runtime/lib/agenix.scm`): a `secrets.nix` in the directory or one above
has a rule for the file with its `publicKeys`, which `nix-instantiate`
evaluates, so that `C-x C-f` on a secret and `C-x C-s` do what `agenix -e`
does, without the plain text in a file. `(define-crypt-recipient-finder
name procedure)` adds a finder: the procedure gets the file's name and the
backend's, and returns the recipients or `#f`. When no finder answers, a
file is for those it was for when it was read, and a new file is asked
about: for gpg with the keys there are, and with a passphrase as one of the
choices. A file that a passphrase opens is written for a passphrase again,
which is asked for each time; with age that takes `rage`, since `age` wants
a terminal for it.

A file with the name of an encrypted one that holds plain text is shown
and saved as it is, still in a secret buffer: `agenix -e` and its like
decrypt a file themselves and run the editor on the plain text under the
same name. For a file that is not there yet nothing tells the two apart,
so a new file in one of the directories of the `crypt-plain-directories`
option, `/tmp` and its like, is asked about before it is saved the first
time, unless a finder says who it is for.

Under it is `runtime/lib/crypt.scm`, for code that has something to
encrypt: `(crypt-decrypt file)` gives the plain text of a file,
`(crypt-encrypt text recipients file)` writes one, for a list of
recipients or for the symbol `passphrase`, `(crypt-recipients file)` says
who a file is for, `(crypt-keys 'gpg)` whom there is and
`(crypt-encrypted? file)` whether what a file holds is encrypted. The
backend is chosen by what the file holds, where its start says so, and
else by the end of the name. The plain text goes to and from the programs
through pipes and is never in a file, and a file is replaced only when all
of it is written, with the permissions that it had (`(replace-file from
to)`).

`define-crypt-backend` adds a backend: a name, and what it can do under
keywords, of which only `#:decrypt` and `#:encrypt` have to be there. Its
files are then visited and saved as the others are:

```scheme
(define-crypt-backend 'rot
  #:suffixes '(".rot")
  #:decrypt (lambda (file) (string-upcase (read-file file)))
  #:encrypt (lambda (text recipients file)
              (write-file file (string-downcase text))))
```

`#:types` names the media types of its files, `#:recipients` and `#:keys`
say who a file is for and whom there is, `#:encrypted?` tells plain text
under the name from what is encrypted, `#:recipients-file` and
`#:read-recipients` name and read the file that lists the recipients of a
directory, and `#:ask` asks the user about a new file.
`(crypt-backend-ref 'age #:suffixes)` reads what a backend was given.

## The password store

`M-x pass` finds an entry of the password store of
[pass](https://www.passwordstore.org) by its name and then asks what to do
with it: copy its password, its user or another field, open its address,
read or edit it, generate a new password for it, rename or delete it.
`M-x pass-browse` shows the store in the file manager, where the same is on
keys for the entry on the line (`?` lists them) and `RET` reads an entry.
`pass-insert` adds an entry with a password that is typed twice, and
`pass-generate` one with a password from the random numbers of the system.
What is copied goes to the clipboard and not to the kill ring, and is taken
off again after the seconds of the `pass-clip-time` option.
`runtime/lib/pass.scm` is the code.

The store is read as it is, without the `pass` program: an entry is an
encrypted file whose first line is the password and whose other lines say
more as `key: value`, written for those whom the `.gpg-id` above it names.
It is where the `pass-store-directory` option says, else the
`PASSWORD_STORE_DIR` variable, else `~/.password-store`. A store of age
files with `.age-recipients`, as passage keeps one, is read the same way. A
change is committed if the store is a git repository, with the words that
pass uses, so both can work on one store; `pass-git-pull` and
`pass-git-push` exchange it, and nothing is pushed unasked.

For other code: `(pass-entries)` lists the names, `(pass-password name)`
and `(pass-field name key)` read an entry, and `(pass-copy-secret text
what)` copies something with the clearing. Code that needs a password for
a host does not ask the store but `(secret-get #:host "example.org" #:user
"me")`, or `(secret-search ...)` for the entries, whose secret is a
procedure, so that nothing is decrypted until it is used
(`runtime/lib/secrets.scm`). The store answers as auth-source-pass does,
from entries named `host`, `user@host`, `host:port` or `host/user`, and
`define-secret-source` adds another source.

## The file manager

`C-x d`, or visiting a directory, lists it, and `C-x C-j` lists the
directory of the current buffer's file with point on the file; `runtime/lib/dired.scm` is the
code. The keys are dired's: `RET` visits, `^` or `DEL` goes up, `m` `u` `U`
`t` mark, `C` copies, `R` moves or renames, `D` deletes, `d` and `x` flag and
delete, `+` makes a directory, `g` reads again, `q` quits. `TAB` opens a
directory in place, `/` narrows to names that contain a text, `.` hides the
dot files, `s` changes the order, `b` goes to a directory of the
`dired-quick-access` option and `r` to one visited before. With two listings
side by side, copying and moving offer the other one as where to.

A file that is not text, such as a PDF or a disc image, is not read:
`RET` hands it to the program of the `dired-open-program` option,
`xdg-open` unless changed, which opens it with what the desktop uses for
its kind. `E` does that for any file, text or not. A text file above
`large-file-threshold` is opened after a question.

With the pointer: a press goes to a file and a second one opens it,
`C-<mouse-1>` marks or unmarks, `S-<mouse-1>` marks from the file point is on
to the one pressed, the middle button opens in another window and the
button for menus lists what can be done. Dragging carries the file, or the
marked files if it is one of them, to the directory it is let go over: a
directory in a listing, or a listing itself, in this window or another.
They are moved, or copied if Control is held when the button is let go,
after a question that the `dired-confirm-drop` option turns off. A file
let go over a window that shows something else is visited there. Files
dropped from other programs are copied, not moved, by `dired-drop-files`,
after the same question. Files dragged out of the window are for the
program that the pointer comes over, which gets their names and copies
them: `(set-drag-payload! 'files names)` says what the pointer carries
while its button is held, and `<drag-out>` is the key that is run when it
has left the window with that, for the mode to forget its own drag.
`dired-mouse-drag` and `dired-drag-out` are the model.

What the pointer looks like, in a window of the system, says what a press
would do. Over the text of a buffer it is what the buffer's `pointer-shape`
option says: `text`, the bar, or `arrow` for a buffer whose lines are
pressed as things, which a mode sets with `(set-local! 'pointer-shape
'arrow)` as `dired-mode` does. Over a mode line and the numbers of the
lines it is an arrow. While a button is held, the command that drags says
what letting go would do, at each move: `(set-pointer-shape! 'grabbing)`
where what is carried would be moved, `'copy` where it would be copied,
`'no-drop` where it cannot go, and `#f` for the look of the place. It is
forgotten when the button is let go.

With no button held, `pointer-move-hook` runs when the pointer has come to
another cell, and a procedure on it says what is special about the place:
`(mouse-position)` gives the window and the position, and
`(set-pointer-shape! 'hand)` makes the pointer a hand there, until it
moves on. So it is over links, in every mode that has them
(`runtime/lib/links.scm`). When a command has waited for a program for a
quarter of a second, the pointer says that the editor is busy, until the
program is done.

`Z` compresses or uncompresses the marked files, each where it is:
`runtime/lib/archive.scm` is the code. A compressed file is uncompressed,
and any other is compressed the way the `archive-compress-extension` option
says, with zstd unless changed. A directory is packed into a tar archive
and stays. An archive is unpacked next to itself and stays: what it holds
goes into the directory if that is one thing whose name is free, and else
into a new directory with the archive's name. `z` packs the marked files
into one archive whose name it asks for, and how the name ends says what
kind: `.tar.zst`, `.tar.gz`, `.tgz`, `.tar.xz`, `.tar.bz2`, `.tar` or `.zip`.

`RET` on an archive lists what is in it. There `RET` shows a member that is
text in a buffer that cannot be saved back, `m` `u` `U` mark, `C` copies
members out to a directory, `Z` unpacks the whole archive, `^` goes to the
directory it is in and `q` leaves. The programs that do the work, `tar`,
`zip`, `unzip` and the compressors, run where the files are: an archive on
another host is listed, unpacked and packed by the programs of that host,
and what goes into or comes out of it is on that host too. For other code: `(archive-file? name)`,
`(archive-members file)`, `(archive-open file)`.

The first line, which names the directory, leads upward: a press on a part
of the name shows that directory, and files let go over a part are moved
there. The button at the side of a mouse that goes back, `<mouse-8>`, shows
the directory above.

Its parts are there for other code: `(dired-open dir)`,
`(dired-file-at-point)`, `(dired-marked-files)`, `(dired-refresh)`.

## The buffer list

`C-x C-b` lists the buffers in groups, one for each project, with marks
and commands that act on the marked ones; `runtime/lib/ibuffer.scm` is the
code, and it is built from the sections of `runtime/lib/section.scm`, so a
group folds with `TAB`. The keys are ibuffer's: `RET` and `o` switch to the
buffer, `m` `u` `U` `t` mark, `*` marks by kind, `D` kills, `d` and `x`
flag and kill, `S` saves, `s` sorts, `/` narrows, `g` reads again and `q`
leaves. Marking on the heading of a group marks every buffer in it. With
the pointer, a press goes to a buffer or folds a group, a second press
opens it, `C-<mouse-1>` marks and the button for menus lists what can be
done.

A buffer that visits no file is listed under "Other buffers", unless its
major mode is in the `ibuffer-project-modes` option, which starts as the
file manager and git; those go under the project of their directory. The
`ibuffer-show-hidden` option says whether the buffers whose names start
with a space are listed; `.` toggles that in the list.

The parts are there for other code: `(ibuffer)`, `(ibuffer-rows)` with
`ibuffer-row-name`, `ibuffer-row-file`, `ibuffer-row-mode`,
`ibuffer-row-size` and `ibuffer-row-modified?`, `(ibuffer-buffer-at-point)`,
`(ibuffer-marked-buffers)` and `(ibuffer-refresh)`.

## Git

`C-x g` shows the status of the repository that the current buffer is in;
`runtime/lib/git.scm` is the code, and everything is done by running git.

| Key | Does |
|---|---|
| `TAB` | Fold or open the section at point: a group, a file, a hunk |
| `RET` | Go to the file and line of a change; show a commit or a stash |
| `s` / `u` | Stage / unstage the file or hunk at point, or the whole group |
| `k` | Discard the change, delete the untracked file, or drop the stash, after asking |
| `c` | Commit: `c` a new commit, `a` amend, `e` extend; `-a` and `-n` are switches |
| `b` | Branch: `b` check out, `c` create, `k` delete |
| `P` / `F` / `f` | Push (`-f` for force-with-lease), pull, fetch |
| `z` | Stash: `z` stash, `p` pop, `a` apply |
| `r` | Rebase: `u` onto the upstream, `c` continue, `s` skip, `a` abort |
| `l` | Log: `l` this branch, `a` all |
| `g` / `q` / `$` | Refresh, quit, show what git was asked and answered |

The message of a commit is written in a buffer: `C-c C-c` commits and
`C-c C-k` cancels. `M-x git-blame` shows who last changed each line of a
file. With `(enable-mode! 'git-gutter-mode)` and line numbers on, the lines
of a file that differ from what git has are marked beside their numbers when
the file is visited or saved.

The parts are there for other code: `(git root "arg" ...)` runs git and
returns what it wrote, `(git-lines root ...)` the same as lines,
`(git-parse-diff text)` takes a diff apart, and `(git-root)` finds the
repository. The views are built from `runtime/lib/section.scm`, buffers of
sections that fold, and the menus from `runtime/lib/menu.scm`:

```scheme
(key-menu "Push" '(("-f" "Force" "--force")) '(("p" "Push" push)))
```

## Spelling

`spell-mode` marks the misspelled words that a window shows; it is on in
text, code and configuration modes. `runtime/lib/spell.scm` is the code, on
top of a few primitives: the editor looks words up itself, in a thread of
its own.

| Key or command | Does |
|---|---|
| `M-$`, `C-.` | Correct the misspelled word at point, or the nearest in the window |
| `C-M-$` | Correct every misspelled word of the buffer in turn |
| `M-x spell-next` / `spell-previous` | Move to the next or the previous one |
| `M-x spell-set-languages` | Choose the languages of this buffer; with a prefix argument, of all |
| `M-x spell-reload` | Read the dictionaries and the lists of words again |
| `M-x spell-mode` | Turn the marks off or on in this buffer |

| Option | Says |
|---|---|
| `spell-languages` | The dictionaries to use, by name: `("en_US" "sv_SE")` |
| `spell-dictionary-path` | Where they are, if not where the system has them |
| `spell-only-in` | The kinds of syntax to check, or `#f` for all of the text |
| `spell-not-in` | The kinds of syntax not to check when all of the text is |
| `spell-personal-file`, `spell-project-file` | The lists of words that are right anyway |

The kinds of syntax are the names of the faces that draw them, and
`(syntax-at pos)` gives the one at a position. Where spelling is checked
is decided by the hooks of the modes, which can be changed:

```scheme
(remove-hook! 'prog-mode-hook spell-in-code)       ; not in code
(add-hook! 'markdown-mode-hook                     ; nor in headings
  (lambda () (set-local! 'spell-not-in '("code" "link" "heading"))))
(set-face! 'misspelled 'underline 'wavy 'underline-color 'red)
```

The parts are there for other code: `(spell-misspellings start end)` gives
the misspelled words of the buffer as `(start end)` lists and
`(spell-suggest "word")` what a word may have been meant to be; both wait
for the dictionaries without blocking. `(spell-accept! "word")` makes a
word right until the editor exits, in one buffer only with a second
argument, `(spell-save-word "word" file)` adds it to a list of words, and
`(spell-correct-word start end)` asks the user about one word.

## What takes time

The editor counts what runs and how long it takes: every command, the
functions of every hook, the other calls into Scheme, each key and other
event with all it leads to, and redisplay. `M-x show-telemetry` shows the
numbers of the session, and of every session with a prefix argument;
`M-x clear-telemetry` forgets them.

`(telemetry-report)` gives the same as text, which is how a program asks,
and `(telemetry)` gives entries to work on, the one that took most time
first:

```scheme
;; The commands that were slow at least once, with their longest time.
(map (lambda (entry)
       (cons (telemetry-entry-name entry) (telemetry-entry-max entry)))
     (filter (lambda (entry) (> (telemetry-entry-slow entry) 0))
             (telemetry-of 'command)))
```

An entry has a kind (`event`, `redisplay`, `command`, `hook`, `call`,
`scheme` or `load`), a name, a count, the milliseconds in all and of the
longest time, and the count of slow times, those of 16 ms or more. With a
true argument, `telemetry`, `telemetry-of` and `telemetry-report` give
the sums of all sessions, which are kept in the file `telemetry` of the
state directory. A server on a socket of its own, as the one for working
on the editor, keeps its numbers apart, in `telemetry-dev` for `dev.sock`,
and gives those of the everyday editor with `'everyday` as the argument.
Only names and times are kept, nothing of what was typed
or of any buffer, and nothing leaves the machine. `(set-option! 'telemetry
#f)` stops the counting.

`(time expression)` logs how long one expression takes, and `(trace!
'name)` every call of a procedure.

## Loading code

`(load "file.scm")` runs a file; loading it again after a change replaces
the definitions. Set `AMACS_RUNTIME` to the `runtime` directory of a checkout
and the editor reads its own Scheme from there at start instead of from the
binary.
