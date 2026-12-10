# The editor's own Scheme

`crates/amacs-scheme` is a Scheme written for this editor. It exists so that
the editor can be changed while it runs, by a person or by a program, without
a Rust rebuild: a definition takes effect at once, every procedure can be
asked what it is, and an error says where it happened and how the program got
there.

The editor used Steel until this was written. Steel is a good Scheme, but it
is a general one: values could not be traced back to their source, a call
could not be suspended and resumed from outside without `call/cc` tricks, and
starting it took a tenth of a second.

## What it is

Source text is read into syntax that knows its position. Macros are expanded
and every name is resolved to the variable it means; the result is compiled
to instructions for a stack machine. Objects live in a heap of numbered
slots that a mark-and-sweep collector cleans, so the crate has no unsafe
code. Nothing depends on the editor: the crate is a library with tests of
its own.

The dialect is R7RS-small with these differences:

- Numbers are exact integers of any size, exact fractions, floats, and
  complex numbers. `(/ 1 3)` is `1/3`, and `(inexact 1/3)` or a float among
  the arguments gives a float. An exact number has a million bits at most,
  top or bottom: a result that would have more is an error, as is a count
  for `make-vector` and its like that is more than can be made at once, so
  that a mistake does not take all memory. Arithmetic with integers is
  quick up to that size. With two fractions whose tops and bottoms are both
  long it is slower: each result is brought to lowest terms, which takes
  time that grows with the square of the length, some 40 ms at a hundred
  thousand bits and two seconds near the limit. It can be interrupted,
  as any code can, and so can `rationalize` and a root of a long number.
  Only the reading of one long fraction, from text, cannot.
  Nothing is divided by an exact zero, a float neither: `(/ 1.5 0)` is an
  error, as `(log 0)`, `(log 5 1)` and `(atan 0 0)` are, while `(/ 1.5 0.0)` is
  `+inf.0`, because a float zero may be a small number that was rounded.
  A result is exact where the argument is exact and the result is known
  to be: `(cos 0)` is `1`, `(log 1)` is `0`, `(sqrt 4)` is `2` and
  `(expt 8 2/3)` is `4`, while `(cos 0.0)` is `1.0`. What is not a number
  is one value to `eqv?`, `equal?` and hash tables, whichever way it came
  about, though `=` says of no two that they are equal. An exact number that the editor
  is given, as an argument to one of its procedures, is the nearest float
  if it is not an integer of 64 bits. Floats are written in base ten only.
  A complex number is a pair of floats, written
  `1.5-2.0i`, `+i` or, by magnitude and angle, `2@0.5`; there are no exact
  ones, so `1+2i` reads as `1.0+2.0i`, and a result whose imaginary part is
  zero is a real number again: `(* +i +i)` is `-1.0`. `+ - * / = expt exp
  log sqrt sin cos tan asin acos atan square` take them, and so do
  `real-part`, `imag-part`, `magnitude`, `angle`, `conjugate`,
  `make-rectangular` and `make-polar`, `number->string`, `inexact`, and
  the questions `number?`, `complex?`, `zero?`, `nan?`, `finite?`,
  `infinite?`, `exact?` and `inexact?`; `atan` only with one argument. `(sqrt -4)` is `+2.0i`, and `(log -1)`
  is `+3.141592653589793i`. The editor does not take complex numbers.
- `call/cc` gives an escape procedure: it works while the call that made it
  is in progress, and is an error where it is called after that.
  Coroutines (`make-coroutine`, `coroutine-resume`, `yield`) cover what
  full continuations are otherwise used for. At most 10 000 coroutines can
  wait for each other, each having resumed the next.
- A handler of `with-exception-handler` is called where the error is, with
  nothing left yet: after `raise-continuable` the code goes on with what
  the handler returned, also inside `dynamic-wind`, `parameterize` and
  `call/cc`. What `dynamic-wind` does on the way out is done when the code
  is in fact left: by an escape, by `guard`, or by an error that nobody
  takes. A handler that returns from what `raise` or `error` raised does
  not end it: the error goes on to the handlers outside. A `guard` none of
  whose clauses apply raises again with `raise`, after its body is left,
  so that cannot be continued from. What nothing in a coroutine takes
  ends the coroutine and is raised anew by its `coroutine-resume`, as
  what cannot be continued from: a handler outside a coroutine cannot go
  back into it. A parameter that code in a coroutine gave a value with
  `parameterize` has that value while the coroutine runs, and not for
  the code that resumed it while the coroutine waits.
- Macros are `syntax-rules`, and keep their own names apart from those of
  the code that uses them, also a macro that a macro wrote. One thing is
  not kept apart: a definition at the top level that a macro writes
  defines that name for all, so a macro that defines a helper there
  gives it a name of its own. A `define` of a name that is a macro makes
  it a variable, as it would any other name. At most 100 000 uses of
  macros are expanded for one form of the top level, and code is nested
  4000 deep at most, which stops a macro that would expand without end.
- A record type's fields cannot have the name of the type, and the
  parameters of its constructor are fields.
- `write`, `display` and their like write all of a value, however long,
  and data that holds itself is an error to them: there are no labels
  (`#0=`) to write it with. What the editor shows of a value, in the echo
  area or in a message, leaves out the rest after 100 000 items or 300
  chars. `equal?` ends for data that holds itself.
- `json-decode` gives the keys of an object in the order of the text.
- Strings cannot be changed in place, and positions in them count chars.
- A vector, a bytevector or a list that is written in the code is one
  object for all the times that the code runs: changed in place, it stays
  changed. R7RS calls that an error; nothing here stops it.
- In the editor some names of files mean what the editor means by them:
  `open-input-file` and `open-binary-input-file` take a name relative to
  the working directory and a leading `~`, as `read-file` does, and
  `file-exists?` and `delete-file` are the editor's own (a link that
  leads nowhere exists, and a directory is deleted with all in it).
  Closing the port that `current-input-port` holds at first closes
  nothing, as with the output.
- `#!fold-case` holds for the rest of its text, also for keywords such as
  `#:Width`, for the names that a `module` form after it keeps to itself,
  and for what follows a form that waits.
- Ports read strings, bytevectors and files, and write to strings and
  bytevectors; there are no ports that write files (the editor has
  `write-file`). A file is read whole when its port is opened, and only a
  file that is one, not a device or a pipe. A textual port is of text in
  UTF-8: a file that is not that is an error, and is read with
  `open-binary-input-file`. Closing the port that `current-output-port`
  holds at first, the output of the session, closes nothing. `display` and
  its like write, unless given a port or `current-output-port` is made
  another, to a buffer that the host takes; in the editor it ends up in
  `*Messages*`. `with-output-to-string` collects it instead.
- There are no libraries or environments; modules (below) are this
  Scheme's own.
- Brackets can be nested 1000 deep in source text.

Beyond the standard: hash tables that keep insertion order, `string-split`,
`string-join`, `string-search`, `string-replace`, `sort`, `filter`, `fold`
and their like, `unwind-protect`, `while`, `define-syntax-rule`, keywords
written `#:name`, and a string at the start of a procedure's body as its
documentation.

Parameters can be optional or given by keyword, written as in Guile, in
any `define` or `lambda`:

```scheme
(define (box text #:optional (pad 1) fill #:key (width 80) height #:rest more)
  ...)
(box "a")                       ; pad 1, fill #f, width 80, height #f
(box "a" 2 #:height 3)          ; optional ones by place, then keywords
```

A parameter that is not given has its default, worked out after the
parameters before it, or `#f`. A keyword the procedure does not take is an
error that names those it does, unless there is a `#:rest`, which gets
every further argument, keywords among them. `describe` shows the
parameters as written, each default with its expression, as in `(box text
#:optional (pad 1))`; `procedure-parameters` gives their names, with
`#:optional` and `#:key` among them.

Of the 1236 tests and test forms in chibi-scheme's R7RS suite that can be
told apart, 1200 pass. Most of the rest are about exact complex numbers,
strings changed in place, re-entrant continuations, and data with labels
(`#0=`), none of which this Scheme has. `tests/r7rs.rs` holds the numbers, and
fails if they get worse.

## Modules

A file that starts with a `module` form keeps the names it defines to
itself, but for those it exports:

```scheme
(module shapes (export area))
(define (area s) (* (side s) (side s)))
(define (side s) (car s))        ; private: shapes:side at the top level
```

What the file defines with `define`, `define-values`, `define-record-type`,
`define-syntax` and `define-syntax-rule` is private unless exported; the
file's code means the private one where it says the short name, also
before the definition. What other forms define, such as commands, options
and modes, is public as it would be anyway.

A private name is still a name of the top level, under the module's name
and a colon: `(describe 'shapes:side)`, `(apropos "shapes:")` and
`(trace! 'shapes:side)` work on it, and another file can call it so,
knowing it reaches inside. There is no `import`: what a module exports is
there for everyone, as names always were.

`(in-module shapes form ...)` evaluates forms as if they were in the
module's file, so that `(in-module shapes (define (side s) (cadr s)))`
redefines the private procedure; a name that it defines anew is private
too. `eval-last-sexp` and `eval-region` do this by themselves in a buffer
whose text has a `module` form, once that module is there, as after the
file was loaded, and `(buffer-module)` says which module that is. A name is
private from when its definition was evaluated or the file loaded: in a
buffer that is evaluated piece by piece, a procedure that calls one defined
further down, which was never evaluated, looks for a name of the top
level.

## Looking at the running program

| Call | Gives |
|---|---|
| `(describe 'name)` | What a name means: how it is called, its documentation, where it is defined |
| `(apropos "part")` | The names that contain a string |
| `(procedure-source f)` | The text of a procedure's definition |
| `(procedure-location f)` | `"file:line:column"` |
| `(procedure-documentation f)`, `(procedure-arity f)`, `(procedure-parameters f)`, `(procedure-name f)` | The parts of that |
| `(global-names)`, `(bound? 'name)`, `(global-ref 'name)`, `(global-location 'name)` | The top level |
| `(global-set! 'name value)` | A definition made by a program |
| `(error-object-trace e)` | The calls that led to an error, as data |
| `(record->list r)` | The fields of any record |
| `(documentation 'name)`, `(set-documentation! 'name text)` | Documentation, also for macros and variables, which cannot carry their own |
| `(load "file.scm")`, `(eval-string text)` | Run a file or a text; definitions take effect at once |

All of it works through `amacsclient --eval`, which is how a program outside
the editor uses it. An error comes back like this:

```
error: car: expected a pair, got 5
  at init.scm:12:8
  in helper, at init.scm:12:8
  in outer, at init.scm:15:9
  in top level, at init.scm:20:1
```

With `--json`, `amacsclient --eval` prints one JSON object for each
expression instead: `ok`, and then either `value` and `output` (what the code
wrote with `display`), or `message`, `location`, `trace` (a list of
`procedure` and `location`), `output` and the `report` above.

A name refers to a numbered variable, not to the value it had when the code
that uses it was compiled. Defining a procedure again changes it for every
caller, including procedures that are built in.

## For the host

`Vm::eval` and `Vm::call` run code and return `Outcome::Done(value)`, or
`Outcome::Suspended` when the code called `%suspend` to wait for something;
`Vm::resume` continues it later with a value. That is what `await` in the
editor is built on: a command that asks a question is suspended, with its
handlers and its `dynamic-wind` cleanups, until the answer is there. If the
question is dismissed, the code is left the way an error leaves it, so the
cleanups run.

Procedures written in Rust get the interpreter's state and their arguments,
and cannot call back into Scheme. That keeps every call stack inside the
machine, where it can be shown in a trace, suspended, and interrupted:
`Vm::interrupt_handle` gives a flag that stops running code from another
thread, and `Vm::fuel` bounds how long code may run: when it is used up the
code is interrupted once, and what it does on its way out, as the afters of
`dynamic-wind`, runs without a limit.

## Speed

Measured against Steel 0.8.3 with the same programs, before Steel was
removed, on the machine this was written on. The last column is the
interpreter as it has become since:

| | Steel | own, then | own, now |
|---|---|---|---|
| Start an interpreter | 124 ms | 0.9 ms | 0.7 ms |
| `fib 27` | 37 ms | 35 ms | 21 ms |
| 1M calls of a host procedure | 86 ms | 56 ms | 35 ms |
| `map` and `filter` over 300k items | 130 ms | 93 ms | 57 ms |
| 1M calls of a closure that assigns | 160 ms | 86 ms | 51 ms |
| 200k string appends and comparisons | 35 ms | 23 ms | 19 ms |
| 100k lookups in an association list | 252 ms | 37 ms | 30 ms |

`cargo run --release -p amacs-scheme --example bench` times a few programs
on the interpreter as it is now, and `--example micro` single features of
the machine.

A loop costs no calls. A named `let` or a `do` whose name is only called as
the last thing its body does is part of the procedure around it: its
variables are that procedure's, and going round is a jump. Any other
procedure that calls itself last starts over in the call it is in. The
common built-in procedures, such as `+`, `car` and `null?`, are instructions
of their own for as long as their names mean what they did at first; a name
that is given another meaning has it at once, also in code compiled before.

The collector's work goes by the number of objects there are, not by how
many there were at most.

`map`, `filter`, `sort` and their like build a list once: they turn the
list they have made around in place, with `reverse!`, where they used to
make a second one. A hash table finds a string without copying it.

In the editor, the interpreter is not what a key press waits for: the
telemetry (`docs/extending.md`) shows the hooks of a command taking a
hundredth of a millisecond, and working out what the screen shows a
hundred times that.
