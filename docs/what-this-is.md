# What this is, in plain words

Every other document here assumes you already speak the vocabulary. This one
does not. Read it first if you are new, or hand it to someone who needs to
understand what the system does without reading any code.

---

## 1. What the application is for

A factory floor is full of machines that each know a lot about themselves —
whether the conveyor is running, how many parts have come out, what the air
pressure is — and share almost none of it. The information sits inside each
machine's controller in a vendor-specific form, under names like
`ns=2;s=Chute1.SortedCount`. Every machine speaks its own dialect.

So when someone asks "how many good parts did line 1 make this morning, and
why was it slower than yesterday?", the answer today is usually a clipboard, a
spreadsheet, or a separate closed system bought per machine.

**This software is the plumbing that fixes that.** It:

1. collects raw signals from the machines,
2. republishes them under names a human can read, in one consistent place,
3. works out the numbers people actually ask about,
4. stores the history,
5. and draws it on a dashboard.

The organising idea has a name in this industry: a **unified namespace**. One
addressable tree where every value in the plant has one obvious address —
`demo/lab/assembly/line1/conveyor/state/running` — and anything that wants
data subscribes to the tree rather than talking to machines directly. Add a
dashboard, a reporting tool, a maintenance system: they all plug into the same
tree, and none of them needs to know what brand the conveyor is.

---

## 2. How it works — following one value

A part drops into chute 1 on the assembly line. Here is everything that
happens.

```
  machine          collector         post office        translator        storage        screen
 ┌────────┐       ┌─────────┐       ┌──────────┐      ┌──────────┐     ┌────────┐    ┌─────────┐
 │  PLC   │ ────► │ gateway │ ────► │  broker  │ ───► │  engine  │ ──► │   DB   │ ─► │ Grafana │
 └────────┘       └────┬────┘       └──────────┘      └────┬─────┘     └────────┘    └─────────┘
                       │                  ▲                │
                  disk buffer             └────────────────┘
                                          (republished, named)
```

**Step 1 — the machine.** The controller's internal counter for chute 1 ticks
from 5 to 6.

**Step 2 — the collector notices.** A small program we call the **gateway**
sits near the machines. It has asked the controller, over a standard
industrial protocol, to tell it whenever certain values change. It gets told:
*`ns=2;s=Chute1.SortedCount` is now 6, at 03:16:44.046.*

**Step 3 — it writes to disk before anything else.** The gateway saves that
reading to its own local disk, *then* sends it onward, and only deletes the
local copy once delivery is confirmed. This is the whole reason the system can
be trusted: if the network drops, or the server reboots, readings pile up on
disk and go out when the link returns. Tested for a solid hour — 3,613,156
readings buffered and every one recovered.

**Step 4 — it posts the message.** The reading is published to the **broker**,
which is a post office for messages. Anyone can subscribe to an address and
get everything posted there. This one is addressed:

```
raw/gw_lab_1/rig_plc/ns=2;s=Chute1.SortedCount
```

Still machine-speak. That is deliberate — this is the unprocessed original,
kept exactly as the machine reported it.

**Step 5 — two programs are listening.**

- The **historian** writes every message to a database, so you can later ask
  what the air pressure was at 2am last Tuesday.
- The **engine** does the translation and the arithmetic.

**Step 6 — the engine translates.** The engine has been given a **model**: a
configuration describing this particular production line. The model says that
`ns=2;s=Chute1.SortedCount`, coming from that gateway, means *"parts sorted
into chute 1 on assembly line 1"*. So the engine republishes the value under a
human address:

```
demo/lab/assembly/line1/chute_1/state/parts_sorted  =  6
```

This is the unified namespace. Nothing in the program knows what a chute is —
rename it, move it, add a second line, and you edit the configuration, not the
software.

**Step 7 — the engine spots that something happened.** The model also carries
rules: *"when that counter goes up, one part was sorted."* So the engine
announces an event:

```
demo/lab/assembly/line1/events/part_sorted
```

A value is a state — *what is true now*. An event is an occurrence — *a thing
that happened*. You need both: the counter tells you where you are, the event
tells you something to count.

**Step 8 — it is stored and drawn.** The historian saves the tree as well as
the raw readings, and Grafana — off-the-shelf dashboard software — reads the
database and draws the charts.

That is the whole path, and those eight steps are the product: a device
onboarded, its data collected reliably, given meaning, and kept queryable.

**An aside: the engine can also do arithmetic.** Given the extra
configuration, it will gather events over a block of time and publish summary
numbers when the block finishes — parts sorted, reject rate, throughput, cycle
time, OEE. Nothing in this repository configures it to, and `CLAUDE.md`
explains why we are wary of it: there is no single correct definition of OEE,
the plant's MES usually already owns the number, and shipping one invites an
argument we cannot win. The comparable products put that sort of computation in
a flow editor and let the customer define it. So read the rest of this page as
describing steps 1 to 8; where it mentions KPIs, windows or shifts, it is
describing machinery that exists and sits idle.

### Two things that make this harder than it sounds

**Data arrives late, and out of order.** If the network was down for an hour,
an hour of old readings arrive in the space of a minute. A system that totted
up "parts made between 10:00 and 10:10" the moment the clock struck 10:10
would publish a number that was wrong and never know. So the engine works on
*the timestamps on the readings*, not on the wall clock, and waits until it is
confident everything for a period has arrived. When late data turns up anyway,
it recalculates and republishes the corrected number — and the dashboard has a
panel specifically for showing which numbers were corrected, so a figure never
changes behind your back.

**Nothing is thrown away on trust.** Every handover writes first and confirms
second, so duplicates are normal and the database is built to discard them.
The alternative — acknowledging before storing — loses data quietly, which is
the one thing a production record must not do.

---

## 3. The terms

### On the factory floor

| Term | What it means |
| --- | --- |
| **PLC** | Programmable Logic Controller — the industrial computer that actually runs a machine. The source of everything. |
| **OPC UA** | The standard language for asking an industrial controller for its data. Think of it as the machine's API. |
| **Tag** / **node id** | One named value inside the controller — `Chute1.SortedCount`. The machine's own name for it, usually unreadable. |
| **Rig** | The small physical assembly line this is being built for. Also simulated in software, so a test needs no hardware. |
| **Cycle** | One complete pass of the machine producing one part. **Cycle time** is how long that takes. |
| **Shift** | A work period — the 6am–2pm crew. The system calculates its numbers per shift, because that is the unit a factory manages by. |

### The moving parts of the software

| Term | What it means |
| --- | --- |
| **Gateway** | The collector. Sits near the machines, reads them, buffers to disk, posts messages onward. |
| **Broker** | The post office. Everything is published to it; everything that wants data subscribes to it. Nothing talks to anything else directly. |
| **Topic** | An address at the post office — `raw/gw_lab_1/...`. Hierarchical, so you can subscribe to a branch. |
| **Retained** | The post office keeps the latest message on each address, so something connecting for the first time immediately gets the current value instead of waiting for the next change. |
| **Engine** | The translator and calculator. Raw machine readings in, human-readable tree and summary numbers out. |
| **Historian** | The thing that writes it all to the database. The standard industry word for a store of process data over time, not our coinage. |
| **UNS** / **unified namespace** | The human-readable tree of everything in the plant. The system's main output. |
| **Grafana** | Off-the-shelf dashboard software. We provide the data; it draws the charts. |

### The configuration — and the two words that get confused

Both are JSON, and they are not the same kind of thing at all. A schema is a
file in the repository. A model is made in the console and kept in the
database.

| Term | What it means |
| --- | --- |
| **Schema** | The rulebook for **the shape of a message**. "Every reading must carry a value, a timestamp, a quality flag and a sequence number." Like the required fields on a form. There are six, one per kind of message. They never mention conveyors or factories — they would be identical for a brewery or a water plant. |
| **Model** | The description of **one production line**. "This machine signal means *conveyor speed*; it is in mm/s; when this counter rises, a part was sorted; calculate reject rate from these two events." Like a labelled floor plan. |

A rough analogy: the **schema** is the grammar of the language; the **model**
is the sentence you write about your particular factory.

One file blurs the line, so it is worth naming: `schemas/model.schema.json` is
a schema **for a model** — the grammar for writing that sentence. It says a
model must have a revision, that an attribute needs an address and a machine
signal, that a shift start looks like `06:00:00`. It exists so that a tool
someone builds later — a web page for editing a line, say — can check a model
before handing it over, and can tell the person what is wrong while they are
still typing. It is not one of the six message schemas, and nothing is
generated from it.

| Term | What it means |
| --- | --- |
| **Attribute** | One line of the model: *this machine signal* → *this human-readable address*, with any unit conversion. |
| **Transform** | The conversion applied on the way — millibar to bar, a status number to the word "filling". |
| **Event rule** | *When this happens to this value, announce this event.* Rising edge, threshold crossed, counter increased. |
| **Revision** | The version label on a model. Every published number carries it, so you can always ask which configuration produced a figure. |

### The numbers

| Term | What it means |
| --- | --- |
| **KPI** | Key Performance Indicator — the handful of numbers a plant manager actually looks at. Nothing more mystical than that. |
| **Window** | The block of time a number covers. "246 parts/hour" is meaningless without "between 03:30 and 03:40". |
| **Throughput** | Parts per hour. |
| **Reject rate** | Proportion of parts rejected — 6 out of 50 is 12%. |
| **OEE** | Overall Equipment Effectiveness — the standard single score for a machine, 0 to 1. It is **availability × performance × quality**: how much of the time it was running, how fast it ran while running, and how many parts were good. 0.88 means the line delivered 88% of its theoretical best. |
| **Watermark** | How the engine decides a window is complete enough to total up, given that readings can arrive late. Internal, not user-facing — it exists so the numbers are right. |
| **seq** | A counter attached to each message so a duplicate can be recognised and discarded. Also internal. |

### Testing vocabulary

| Term | What it means |
| --- | --- |
| **Drill** | A deliberate disaster, run as a test: kill the broker, cut the network, kill the gateway mid-flight — then check nothing was lost. |
| **e2e** | End-to-end. A test that exercises the whole chain from simulated machine to stored row, rather than one piece. |
| **Fixture** | A prepared example used by tests — here, the two sample production lines in `testdata/models/`. |

---

## 4. Where to go next

| You want | Read |
| --- | --- |
| To run it | `README.md` |
| The current state of the project | `docs/handoff-2026-12-09.md` |
| Why a specific thing is the way it is | `docs/decisions/` and `docs/plan-1-rulings.md` |
| What a model file looks like | `testdata/models/README.md` and the two files beside it |
