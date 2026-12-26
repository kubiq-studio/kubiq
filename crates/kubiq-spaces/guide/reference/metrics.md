# Read the numbers of a space

Kubiq measures each space while somebody looks at the numbers. Use them when a space feels slow, when its
memory grows, and once before you pack it. There are two places:

| Place | Shows |
|---|---|
| The **Stats** tab of the **Inspector** tool | All numbers of one space, with the history of the last minute |
| **Running spaces**, the second button of the row with the tabs | One line for each open space. It is there to find the one that costs too much, and to stop it |

A script cannot read these numbers. "n/a" means that nobody has the number. It does not mean 0. On macOS and
Windows the processor and the real memory are "n/a" today.

## The four numbers at the top

| Number | Means | Good | What usually makes it high |
|---|---|---|---|
| Processor | The share of one processor that the space used in the last second. 100 % is one whole processor | Under 5 % at rest | A timer that does all the work again on each tick |
| Real memory | What the process of the space holds. An empty space also needs some 25 MB | Flat after some minutes | A list that only grows: logs, points of a chart, undo steps |
| Busy | The share of the time in which your code ran | Under 10 % at rest | As for the processor |
| Timer delay | How late the latest timer of the last second fired | Under 20 ms | A long step before it. The script has one thread, so a timer waits |

The processor has a limit: half of one processor over time. Over it Kubiq holds the space back, and the
line under the number says for how long. A number near its limit is yellow, and at the limit it is red.

A processor share that is higher than the busy share is not your handlers. It is the engine: it compiles at
the start and frees memory.

## The event loop

A **step** is one run of your code: a handler, a timer, or an answer that you waited for.

* **Median step** and **p95 step** are of the last 512 steps. Of 100 steps, 95 are as fast as the p95 or
  faster. A person feels a step over 50 ms.
* **Longest step** is of the last minute. Compare it with the step limit at the right. A step over the limit
  is stopped.
* **Runs now for** shows only while a step does not end. Then something hangs, often a loop.
* **Queue** is what waits for your code. Over 0 for some seconds means that events come faster than you
  handle them.
* **Timers** and **Open calls** must not grow. If they do, an interval is not cleared, or a call never ends.
* **Events in** and **Messages out** count from the load. Many messages for one event mean that you call
  `refresh()` in a loop.

## Find a slow handler

1. Open the Stats tab and use the space for a minute, as its user does.
2. Read the first row of the table of handlers. The table adds up the last minute, and the handler with the
   largest total is at the top.
3. Compare **Runs** with **Mean**. Many runs with a small mean: call it less often. Few runs with a large
   mean: do less in it, or split it with a timer.
4. Change it, save, and read again.

| Name of a row | Is |
|---|---|
| `timer 1000 ms` | A timer with that delay |
| `action <surface> <name>` | A handler of a component |
| `command <id>` | A command |
| `answer` | The code after an `await` of a call, such as `proc.exec` or `http.fetch` |
| `load` | The first run of your program |

Give your components an `id`, or you cannot tell the rows apart.

| You see | Do |
|---|---|
| A timer with a large mean | Keep the history and add one point. Do not build it again |
| An action that runs for each letter of a search | Wait 150 ms after the last letter, then filter once |
| A long step at the start only | Put the frame up first, then load the data in parts |
| Every handler is slow | The tree is too large. Send some hundreds of rows at most, and filter in the script |

## The heap

The heap holds the values of your script. Its limit is `limits.memory_mb`, and a space that reaches it stops.
The counts of objects, strings, functions and arrays say what kind of value grows. Note them, use the space,
and compare. Objects that grow with each tick are a list without an end. Functions that grow are handlers or
timers that you add again and again.

## Powers and programs

Each power (`fs`, `http`, `proc`) has one row, counted since the load.

* **Errors** over 0: read the console. A call that the user denied is an error too.
* **Sent** and **Received** are the sizes of the arguments and of the answers. A large **Received** each second
  means that you read more than you show. Ask the program for fewer fields or fewer lines.
* **Mean** and **Longest** are the time until the answer. Your code does not wait in that time, but the
  user does.

**Running programs** are the ones of `proc.spawn` that have not ended. Two rows with the same program often
mean that a reload or a new selection did not end the old one.

## Pages

A page runs in a browser and not in your script, so it has its own numbers.

* **Processor** says "about", because the browser can put two pages into one process. Then each of them shows
  the time of both.
* **Heap**, **Nodes** and **Listeners** are of the page. Nodes that grow while the picture stays the same are
  elements that you add and never remove.
* **Layout**, **Style** and **Script** are the total time since somebody looked at the numbers.
* **Pictures** are the frames that the page sends. A page at rest sends none. An animation that never ends
  costs the page, the browser and the window. Stop it when nothing moves.
* **Blocked** counts requests that no `[web]` row allows.
* **No answer** means that the main thread of the page waits or works.

All spaces share one browser, so it has a line of its own. Its memory says "at most", because memory that its
processes share counts more than once.

## Drawing

Each panel of a space has one row. These are the times of Kubiq and not of your code, but your code decides
how much there is to draw.

* **Parts** is the number of components, or of nodes and edges of a canvas. It is the usual cause of a high
  time. Show fewer rows, or one page of them.
* **Draws** is how often the panel was drawn in the last minute. Moving the pointer or scrolling draws too.
* **Change** is the time to take in your last update. **Layout** and **Paint** are of the last draw.
* **Longest** is the longest draw in the last minute. Over 16 ms a movement is not smooth. Yellow is a draw
  that a person can see, and red is one that a person waits for.

In **Running spaces**, the drawing time is the last draw of all panels of the space. It is "n/a" for a space
that has not been in front yet.

## Who reads the numbers

No tool gives these numbers. Ask the user to open the Stats tab and to tell you the values, or to send a
screenshot. The numbers under `worker`, and `memory`, `timers` and `longestUs`, are what the space says
about itself. Kubiq measures the others from outside. No limit uses a number that a space says about itself.
