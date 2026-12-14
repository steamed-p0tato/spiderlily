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

```text
                                                                   -   : :
                                                                            <
                                                                              =
                                                             ]   :::         ==-=
                                                   ::      =*: -::=*=:        ===
                                              :  -          ==    =:==        ====
                                            =:-=                   ===*:      ====
                                           =-==-           ===@=   ===+@      ====:             ]                          -
                                @         :====        :=-:     =  =====}     ====>             :                          =
                                :         ===*]=  :   <==:          =====- :  ====*    +}@      -                         =
                             >            -[[===    =====         @[-====*   ======:   # -=-[   =                        =
  @                           :          :======   ====]-:<)):-====:::>===   ==}===:   -   ==@           @              =
   :                         =   :       ======= --=+=@: ========#=::  -==: ======*    =    ==-@                       -
    -                            =      ===-==== :+===@ :-=+======+[   ===-:==+===:   :      ===        -
     :          -          =:    -  - ---==:===- +)==*%+-+============-]<=:====== :=:::--:   ====              -
                          ]=-     =<* ===== -== :=>====-<>@@)::  =====+-%=-*  =-=====: -=[== ====#     :      -    =
        =                 *-==   ->>>-<:==-  ==  =@==+=====   =  +-      ]===-=:=================>    <      :    :
         =    )    :      [-==   >=*=:]====-  :  ==**+==== :==- @> <:--=--=+=+- --- :  ===}  ====== =           =
           -        :     --===- :===:+<=====- -:+==@+==-::==--+-  -:-:==:@}+*-====}   ====  :===-@= :      - =                     @
            ::        =    =====:-:>=--*-========<*+=@=+ =--:)==}- -:=:=  %)]=--===== @====  ====-  =      =          }            :
       =       =        -   +[*+== :::=< ==-======>*=>-=========:: :-=:=:-=+=*= ::========= ====:  :    - =
:    :           =        -  ===*-= :  =)>= ===--=)<): :  =======:-:::=-:@====: = ======*= @====   - -   =          -           -
      =   =         =         =-=>=: :-==+> ---:--)}:@@  ::====#==--==-::=====    -:====[= ===: :::     : :        :          =
   -   =    -    -     =        #=+@==:*=+===> -=:)===#  :@=====]===-= -=====> :  <====@= =-= : :-==+=--=                  -        <
              -   =        -=:@   #++==:-======@   ===[  @====:====>*=<-=====  :+====+<= ::=--  ======-         -        =         -
      =        -   -   >:-=====-=   +====:-:====+ ::-==+ ====- -=====+=}-==== :#======-====-- -:=---=:    #*   :      =          =
        -           =-::--===+--+======---::======-: ==*===*---==--=<==*:::=======--  --:-==== -====-====@<  :    =:          =
          = =      == =    ::@==-===+================ ::- = -======----==--:-:-=:  ::-    : ==-=-==:-=*-=====              -
=           -         - = >======:---=: :   -:       :=::::@+-====++@=   :-=- - ::=*>---=:*>>-=->+}@-==-======#        +      =
   +           =@=   -=:  =-===-  :  <-=::      -=====:::: >+@=:-=-*= @=-::-=:=======+<==[>+=======+]=  =:::===-  =         =
       :                [-   ::    -=--    - = :-===-==- ===>:@:-==@<=[*- ->:-: >========+====+:  :=:=----===            =          =
           ::     -     %        [=-==    : :=@%>== =<-=:=======:-=[>==== ---===::   = :  = -  =    =@ +              =          =:
  -       :     :=  =           }+===     ===%#==:*-+== - +=%}==[=*][=*-:  -====-  -    =-+= :    =  ===]          =          --
     :                ::        +==: = -====== - #==--  - >==)==]===]] -    ===== =   =  ===    =   -:===      -=          =
       ::                 =     ===   +=:   -   --==-  :-  *==}>=@]]   :    #=====   ->  ===---        === =           =
          :-                   ---   :=:::      :==-=  :-   :-=>*>%-        %=====      : =--    <      =      @
              ::  :             ==   =   -    :-:==-   ::    ======*        --===:        -=       =         :
                  :=-            -         -   )===<  -       ===+>=   :+--     -    -    :}         :-     -
      @               ::  :-: :    :-: :     : :==== :          <===@     :       : =    -<             =                           =:
         :               ::            ::   =   =<==             ====#             -                     = :-                  -
                               : :::: >]         )=-:           ==   =:)    :    -                     :
                     ::   ::-:                     ]<           =*                    :
                                                                ==
                                                                =
                                                               :=
                                                               -}
                                                               =%
                                                               =@
                                                               =>
                                                               ==
                                                               =                                                                      :
                                                              :=
                                                              -=
                                                              ==
                                                              =)
                                                              =}
                                                              =@
                                                              =@
                                                              =#
```

*Hand-made ASCII art of [`spiderlily.jpg`](spiderlily.jpg) (135×59).
Plain text: [`assets/spiderlily-ascii.txt`](assets/spiderlily-ascii.txt),
render: [`assets/spiderlily-ascii.png`](assets/spiderlily-ascii.png).*

**Status: Phase 3 complete.** Engine + CLI implemented and verified.

## Layout

```
spiderlily/
  Cargo.toml                    workspace (rustbot-core + rustbot-cli)
  ARCHITECTURE.md               Phase 1: pybot extraction (approved)
  assets/
    demo.gif                    terminal demo (README banner, via gifos)
    spiderlily-ascii.png        hand-made ASCII art render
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
