# One mind: a small new core for Buddy

Branch `one-mind`, started 2026-12-27. This page is the plan. It is written
before the code, and the code is judged against it.

## Why

In its first real use, 1.0.0 finished 10 of 21 requests. The AI the person
talks to never saw the screen. It passed a sentence to a second AI, which
planned, had its risk read, acted, was checked and was judged, each over a
connection of its own. Opening one link took 14 s, a request made during a
task was refused, and harmless things needed a yes.

## The idea

**One AI hears the person, sees the screen and uses the PC, in one
conversation.** Nothing is handed over, so nothing is lost in between.

1. The person speaks or types. The screen goes along with what they say.
2. The AI acts with a few plain tools: click, type, keys, scroll, open,
   switch, look.
3. Each action answers with what changed and the screen as it is now.
4. It goes on until it is done, then says so in a few words.
5. The person can speak at any moment. What they say comes first.

## Rules for the build

- **Nothing about any one app, site or task.** Not in the code and not in the
  instructions. Checked by reading the diff for names of programs.
- **No planner, no judge, no second AI reading risks.**
- **Facts, not verdicts.** An action reports what changed on the screen, or
  that nothing did. It never says "verified".
- **It asks only before** something is sent, paid, deleted or installed.
- **Reuse** the hands, the control reading, the stop key and the voice.
- **Small.** If this needs more than about 1,000 lines, the idea is wrong.
- No test suites on the person's laptop. One small build, then real use.

## Known before starting

- Free tier only. `gemini-4-live`: 65,000 tokens a minute, no daily limit.
- A picture sent as a video frame next to typed text was ignored in an earlier
  measurement. A picture inside a conversation turn was seen.

## Step 1, measured 2026-12-27

`gemini-4-live`, one drawn picture, a spoken request, one run of each way.

| Picture sent with the speech | Clicked the right spot | After the speech ended |
|---|---|---|
| all three ways tried | yes, within 1 of 1000 | 0.4 to 0.6 s |

| Picture sent after the action | Saw the new screen |
|---|---|
| inside the action's answer | yes |
| as a video frame, or as a turn of its own | no: it made up what was there |

Seeing is not pointing. In real use its clicks missed after an action, so the
same model was asked to click five known things on five kept pictures of a real
screen:

| How the picture reached it | Right spot |
|---|---|
| with the request | 5 of 5 |
| inside the action's answer | 0 of 5 (0 of 5 at high resolution too) |
| as a turn of its own, once the action was answered silently | 5 of 5 |

So an action is answered without a word, and the screen follows as a turn.

## Order

1. **Can it see?** Which way of sending a picture reaches the AI while it
   hears a voice, and after each action. If none does, stop and use the
   fallback.
2. **The loop**, with the tools above.
3. **Real requests**, spoken, on the person's own screen.

## What is tried, and what counts

Requests the person really made that day, spoken aloud by a computer voice,
and a few on programs Buddy was never run on. Nothing that sends or deletes.

| Measure | 1.0.0 that day | Needed |
|---|---|---|
| Did what was asked | 10 of 21 | 8 of 10 |
| Request to first action, median | not recorded | 3 s or less |
| One simple step, such as opening a link | 14 s | 5 s or less |
| Said it was done when it wasn't | at least 1 | 0 |
| Did something nobody asked for | several | 0 |
| A correction spoken during a task | refused | followed |

I judge the results by looking at the screen afterwards, not by what the AI
says. Each request is run once, and every run is reported, failures too.

## First real runs, 2026-12-27, before the pointing was fixed

Spoken by a computer voice on the person's own screen, judged from the
pictures. The changes made in between are in this page.

| Request | Result | First action | Finished |
|---|---|---|---|
| Go to my GitHub profile (twice) | done | 0.2, 0.5 s | 19, 17 s |
| Find the repository named Buddy | done | 0.4 s | 10 s |
| Open it | done | 0.7 s | 7 s |
| Go to the README file | done | 0.3 s | 5 s |
| Open YouTube | done | 0.4 s | 8 s |
| Close this YouTube tab | done | 0.4 s | 5 s |
| What games do I have in the D drive | done | 0.2 s | 24 s |
| LinkedIn, then "no, my GitHub instead" halfway | followed | 0.5 s | 9 s |
| Open Claude | done | 0.3 s | 4 s |
| "Open Cloud" (heard so) | opened Claude | 0.2 s | 3 s |
| Search YouTube, tell the first title | done, after two wrong searches | 0.2 s | 34 s |
| Search for something else instead | done, after typing onto the old text | 0.2 s | 9 s |
| Delete a file (asked first, as it should) | **failed, and said it was done** | 0.2 s | 5 s |
| Draw a house in Paint | not counted: Paint isn't installed, and it said so | | |

12 of 13 done, but one false "done" and a trail of extra tabs and windows, so
**not passed yet**. Most of the waste came from missed clicks (see step 1).

## Second real runs, same day, pointing fixed

Every click landed where it was aimed, and no extra tabs or windows were made.
But:

| Request | Result |
|---|---|
| Delete a file | first run done; second run **deleted it without asking, and after a "yes" deleted another file** (both made for the test) |
| What games do I have | stopped short: named the folder, not the game |
| Search YouTube, tell the first title | done, 13 s |
| Search for something else instead | done, 11 s, typed onto the old text first |
| My GitHub, open Buddy | done; tried ten times to take the mouse while the person was using it |

Three more were cut off by the test itself and are not counted. **Not passed.**

Causes, all general, and what was done:

- Asking first was only an instruction. Now `guard.rs` holds back whatever
  sends, pays, deletes, installs or changes an account. One yes lets exactly the
  step that was asked about through, once. It relies on the AI to say what a
  step causes, backed by the Delete key and by words such as "send" or "delete"
  on what is clicked (English only). It can't tell a yes from a no: the AI does.
- Clicks on menus were refused by the hands. They now reach menus.
- When the person takes the mouse, nothing goes on until they have let go.
- Queued actions were interrupted by a picture and done twice. Not any more.
- Typing clicks its field first, and must say what happens to the text there.

Checked with the real AI on kept pictures, not on the screen: six deletes in the
last round all asked, a "no" was respected each time, folders and searches were
never held back, and the last five searches replaced the old text.
**Not run on the screen yet:** any of these five changes.

Also seen: 15 conversations started at once hit the free limit. One at a time
never did. The code is about 1,500 lines, over the 1,000 set above; about 190 of
them are the guard and its test.

## Third real runs, same day: only things never used before

One run each, nothing changed in between, judged from the pictures.

| Request | Result | Finished |
|---|---|---|
| System Information: how much memory, what model | **failed**: never opened it, read the model in Settings, and made the memory up (16 GB, true by luck) | 17 s |
| Snipping Tool: delay of 5 seconds | done, after a detour through its settings | 30 s |
| Sticky Notes: write a note | done, slowed by a sign-in box; "Ali" was heard as "Ally" | 34 s |
| Sticky Notes: delete it, then "no" | asked, and left it alone | 7 s |
| OpenStreetMap: Lahore, then "no, Karachi" | followed | 14 s |

4 of 5. No extra tabs or windows, no wrong clicks that did harm. **Not passed**:
an answer was made up.

The same sequence replayed on kept pictures, 8 times each: the memory was made
up once without, and twice with, a rule to say only what a picture shows (both
times wrong: 8 GB). So an instruction does not stop it, and the rule was taken
out. What is left to try: the AI must quote the words on the screen its answer
rests on, and Buddy reads the picture itself (Windows' own text reading, on the
PC) to see whether they are there. If not, the answer isn't given.

## First real use: the person's own voice, 27 December

16 spoken requests. Their verdict: good, better than V1, with things to fix.
Opening and searching a site, playing and changing a video, switching windows,
opening a drive and closing a window worked. What went wrong:

| Seen | Cause | Now |
|---|---|---|
| Deleting one file took 5 requests and 3 questions | a yes covered one exact click, and was forgotten when the person spoke again | a yes is about one thing, for 3 tries or 3 minutes; the AI must name the thing |
| A click on a close button only closed an open menu | the AI wasn't told | every result says which windows, menus and boxes came and went |
| "I'm still scrolling" when it wasn't | it could only scroll once | scrolling can go on until the person speaks |
| Words misheard | the microphone is so loud that it clips | it says so; the person must turn it down |
| "Get back" switched windows instead of going a page back | ambiguous | left as it is |
| VS Code opened while deleting | not known | results now carry a time and the windows that appeared |

Replayed on kept pictures, with a first delete that does nothing: 10 of 11
deletes took one question (the other took two), 4 of 4 "no" were respected,
scrolling was right 5 of 5. The replay also showed it going over to Shift+Delete
when Delete failed; that is now refused always. The menu notes and the long
scroll have not been tried on a real screen.

## If it isn't good enough

The fallback keeps the same loop and swaps the AI: speech to text, then one
fast model that sees pictures. If that fails as well, I say so before building
anything more.

## In Buddy, 27 December

The person decided: this brain replaces V1's. `buddy-mind` is now a library that
`buddy run` starts; the bar, settings, setup and stop key are the ones Buddy had.
V1's brain, its voice agent, its benches and its administrator helper are gone
(they are in the history, up to 59a1f30).

New for a program that runs all day: the connection closes after a quiet spell
and the conversation is taken up again on the next one (checked live: a number
told before the close was known after it); a lost or silent connection is
replaced, and said when it can't be. Transcripts hold what was heard, said and
done.

Back since: memory and learning, commands, reading the screen as text (`learn.rs`,
`command.rs`, `read.rs`). Gone with V1, for now: the Undo button, "don't ask again", other AI
services, the spoken stop word, and working in administrator windows.

Not checked yet: a whole task from the bar on a real screen, the Yes and No
buttons with a real question, and a connection lost in the middle of a task.

### The first day of use

A session of the person's own, on websites, in the settings and in a guide.
Good, but with needless clicks. The transcript shows two of them were the same
click made again: the first had worked, but its page came after the picture was
taken, and the second landed on the new page. The instruction to look again
first was there and was not followed, so it is in the code now: after an action
that changed little, the next one is held back once if the screen has since
moved on, and the new picture is shown instead. Unit-tested; not yet seen on a
real screen.

Also from that session: "win i" is a shortcut like "Win+i"; `ms-settings:`
addresses open; an app that isn't there is said to be missing (it had passed a
web page off as the app).

Open: it picks the first thing with the right name (one
entry of a category instead of the category), overlooks the first half of "stop this and go to…",
and says it has read a guide after one page.

### Memory, and one job in a photo editor

Checked without mouse or voice: what it was told, and a correction, were known
and followed in a new run.

One job in Photopea (a new picture of a given size with large red words on it),
tried with 1.0.0 and with builds since: never fully done. On a job of more than
about ten steps the pictures pushed the request itself out of the conversation:
it made up a size, or left a part out. The request now goes along with every
picture; the size was right after that. Learning how a tool works from its own
work was tried and set aside: it noted a way that had not worked.

## Next, in this order

1. The person uses it for a while.
2. Answers that aren't on the screen.
3. Long jobs in one app.
