<p align="center">
  <img src="assets/demo.gif" alt="SpiderLily terminal demo" width="760">
</p>

# SpiderLily

A fast, scalable, zero-LLM conversational rule engine in Rust, inspired by
[`huggingface/pybot`](../pybot) (see [`ARCHITECTURE.md`](ARCHITECTURE.md) for the
Phase 1 extraction).

*Demo GIF made with [gifos](https://github.com/x0rzavi/github-readme-terminal)
— see [`tools/make_demo.py`](tools/make_demo.py) to regenerate it.*

<p align="center">
  <img src="assets/spiderlily-ascii.png" alt="spiderlily.jpg rendered as ASCII art" width="760">
</p>

````text
                  .          .                                         .....
 .        .                                 .i     .^`         .     ..^.  ''..   .
                                                     '`f                  .   ...
.                                         Z:`-`]< .   :}?.
                                .!'i  ` ' ['`')l{I"^.`.{__                       . .
                              ^~}]``,```.'' ' `/x/I.".:[{[. .                       .  '
                      `      .1|t^^:^``i>i::^?.<[\).`^,}j[,.`...                      `..
                           .`^~ru-"l'^cjl;`.`,^I()]x^I"1u(>.'fm~'...                  `.
 .                   " . ....l~(r}^ ?\)(^`'"iai<i?/|`^[|1[j,">^!/}^,                 '      ...
  .                 ., i'^'. i)/1~^!\tw^cj?rtt![".?}!`(jn\i;")^:+\ot..   .          '         .
   I.      .       t,''}.^'.>f>{\i.Crj\"\+/)|r~[_`[-_{|))z,^,;ii.)t_;`'..}        ..
    i      I      `!l.`':c."\/^|?{{/n|rf|ri..)tj/\u,X,>-]?-1\u|),:/fz`' ''  . .  l          .
     ^.     !     z>i':~X-{ \_ ')`rO\rt-|? .1`1.`IlL{[]l!{1\]}?C)~?|c" l.'. .; .?
       ` ._  "    ftt-:1X(_))x})`"ncUjt-"!|^1(i`:_:-]Xb1+>:- {(<"}_\]l|+^'^.\ t
   .~  .I ~    >   _?n-;cj>{-(~[/}rzjd_,l_{k\f)[!!`,JUflt>-~.1(_^itvr^""^"',1               '
    .[    !^.'``"+.'ntn["I:)Iti+-)(Xxn-{<|))]^I:;^l^ftc;:+1tz|v\^\|)"`,``':`''^`  >        i
.'  < ..   `.]`^;>:^l>x<~>`+fj.>!ii|[>[^"v_1c>+^^1Iht// :>i}|rQ[]((,:-`".] ..^.` r '     )
  ?  ;  "  .(..').`^`,i\x?i;|t_C~+>Xxf/`iff_>U1}fI+tf|/:`:X/|L\I-_l"_+f}}1 .'..'^'.   .i     &
   :. ;   ?  1  .^,I::~>t\|f^!tvf>'`~|p`Jtx1:--)uiI{f)`;}{-[/^vO}),^})j;  '. .I^'" .~'      .
    .? ?   :. +~ii|/[-;z_t)[~<i|/f;?.\~.{n?>)]>!|v}>_j<{1?>! +|?>)`~!~?_)lL. +  '{'.    .) .
      .}''   }i`` 'i\|crt)\\]+~+t~\(1]"+"l!f?1]+l>|+~,[I`~,,> .! [+[,?,1-)1_?: .     l;  . .
`1       >!'.'"^`<^?})_;'!,;;- .^,`i,;_[<:b|[?)jtIb"<}{;]r)~\\_})[>(|{(}"'i]|(`  `(.'. .i^
.   lB     ^`.^ .hI',`.'[,:> '.">l?/{}r[[v{_l~|JCU>i>`);||/(1|fQ1_x[`|[+t^;I[~:,'`'.'!...   .)
I ..  I  ]`  }  .]. ...1r<  `+>\mv/~>U+!+/|\-+t/}\?;;_}-+}'`'~<:..'i..)i{.` .   .'^`.     -"
  `.    ,...'..<]U[!_-nr( "l{j/t)1i]1l`_;|C?-Cu{m)".`Of\|']^" !t-:'^-`) \['`'.'I^...   _,
     :   ... '.  .I''.n)^ .i.'.^^ ]1_,'|'I++n_vJ"''``l{f__`:~X^{>_-;'^`.`!]+.```.''l,
      .'`i. ..''''` . ]<,.I^l'"`.n<{1' ~`'?]nur,:.'`.`?~1[,^"-.c+`^`:+',''''';,`
        .``^!+,''`'.  ._.'.`` i.[d\-j.].^`'^tvc].`[`_^l;~"''t^,?1'^`^``-`'`"~. `       '      .
    .>       ,`,I"` '..:^'.i"( "_')[(`..^'.. <)xU'``{`."'^;^.`^\"''...... >        .       ')
       .i       `'`^[I''^^),", `.`:t1"..  .'.f"_t\ ..,.`.i`` .'... .. .  ?  ..;<]_J0|(i.'.
               "I'+]i.`'    .      `|"".    ./.     ..'`    ..         I
                                            '|      .          `~' '?
                                            `r                                   `
                                            ^r
                                            !w                          ....
                                   . .      f`                 .
                                         . .\.
                                            |.
  .                                         \
                                           .f
                                           ^\
                                           ^j
                                           ld
````

*ASCII art generated from [`spiderlily.jpg`](spiderlily.jpg) with
[Ascify-Art](https://github.com/Akascape/Ascify-Art) (default charset, tight crop,
scale 0.13, 95×43) — see [`tools/ascify_spiderlily.py`](tools/ascify_spiderlily.py) to
regenerate. Plain text: [`assets/spiderlily-ascii.txt`](assets/spiderlily-ascii.txt).*

**Status: Phase 3 complete.** Engine + CLI implemented and verified.

## Layout

```
spiderlily/
  Cargo.toml                    workspace (rustbot-core + rustbot-cli)
  ARCHITECTURE.md               Phase 1: pybot extraction (approved)
  assets/
    demo.gif                    terminal demo (README banner, via gifos)
    spiderlily-ascii.png        spiderlily.jpg as ASCII art (Ascify-Art)
    spiderlily-ascii.txt        same art as plain text (README block)
  schemas/
    rule_schema.json            JSON Schema (draft 2020-12) for rule packs
  examples/
    sample-pack.json            12-rule sample pack (safety, name/budget
                                slots, carried topic, no_repeat, fallback)
    evals.jsonl                 13 cases / 18 turns (single + multi-turn)
  crates/
    rustbot-core/               engine: normalizer, matcher, SessionMemory,
                                calibrated arbiter (src/engine.rs,
                                src/normalizer.rs, types in src/lib.rs)
    rustbot-cli/                REPL + --eval batch metrics (src/main.rs)
```

> Note: the Rust crates keep their historic `rustbot-core` / `rustbot-cli`
> names so existing `cargo run -p rustbot-cli` commands keep working.
> The project brand is **SpiderLily**.

## Rule packs

A pack is a JSON object `{"version": 1, "rules": [ ... ]}` validated by
[`schemas/rule_schema.json`](schemas/rule_schema.json) and mirrored by the
`serde` structs in `rustbot-core` (`RulePack`, `Rule`, `Triggers`,
`RequiredContext`, `SlotExtractor`, `MemoryWrite`). `Engine::from_pack`
rejects duplicate ids, invalid regexes (triggers and slot extractors),
empty `responses`, and out-of-range `priority`/`confidence_weight`, then
pre-compiles phrases into one aho-corasick automaton, regexes into
per-rule `RegexSet`s, and slot extractors into compiled `Regex`es.

Engine semantics:

- **Safety band:** matching rules with `priority >= 9000` win outright
  (highest priority first), confidence 1.0, never escalate. Everything
  below is scored on trigger coverage × `confidence_weight`, priority band,
  own-topic (this turn) vs carried-topic (session `active_topic`) weighting,
  and required-context match; final confidence folds in the margin over the
  runner-up. Below `--threshold` (default 0.35) the engine abstains:
  `reply: None, escalate: true`, and no `memory_writes` are applied.
- **Declarative memory writes:** `memory_writes` (e.g.
  `{"op":"set_slot_from","slot":"user_name","from_slot":"user_name"}`,
  `{"op":"set_topic","topic":"cooking"}`) apply only when the rule wins —
  no per-candidate session cloning. `{slot}` response templates then
  interpolate session slots overlaid with this turn's extracted slots.
- **Normalizer:** lowercase, punctuation cleanup, contraction/slang map,
  and 1-edit typo correction only when unambiguous against the trigger
  vocabulary (corrections recorded in `Normalized.fixes`).
- **Topics / no_repeat:** own-topic matches outweigh carried-topic matches;
  `no_repeat: true` pools a candidate out while a fresh alternative exists
  if it would repeat the last bot reply verbatim.

## Usage

```sh
# Interactive REPL
cargo run -p rustbot-cli -- --rules examples/sample-pack.json [-v]
#   -v prints [rule_id=... confidence=... escalate=... latency_us=...]
#   /reset clears session memory, /exit quits
#   --seed <u64> makes response-template choice deterministic per turn history
#   --threshold <f32> sets the abstention threshold (default 0.35)

# Batch evaluation (JSONL: single-turn {input,...} or multi-turn {turns:[...]},
# session reset per case; expect_rule/expect_escalate/expect_reply/
# expect_reply_contains per turn)
cargo run -p rustbot-cli -- --rules examples/sample-pack.json --eval examples/evals.jsonl
#   -> {"accuracy":..., "false_positive_rate":..., "abstention_rate":...,
#       "p50_latency_us":..., "p99_latency_us":..., "top_failing_cases":[...], ...}
```

## Build / test

```sh
cargo test --workspace     # 32 tests: schema types, normalizer, engine, CLI
cargo clippy --workspace
```
