<p align="center"><img src="assets/logo.svg" width="96" alt=""></p>
<h1 align="center">Buddy</h1>
<p align="center">Talk to your Windows PC, and it does the work.</p>

Buddy is a small bar at the top of your screen. Hold a key and say what you want. It hears you, looks at your screen, and uses the mouse and keyboard to do it, in any app. You can correct it while it works.

> "Open YouTube and find a good cooking video."
> "How much memory does this PC have?"
> "No, the other folder."

This is the first release. It is useful, and it still makes mistakes: see [Limits](#limits).

## Install

You need Windows 11, a microphone if you want to talk, and a free Gemini key.

1. Download **BuddySetup.exe** from the [latest release](https://github.com/fahadazizz/Chuddy-Buddy/releases/latest) and run it. It needs no administrator rights. The program isn't signed yet, so Windows may warn you: choose **More info**, then **Run anyway**.
2. Get a free key at [Google AI Studio](https://aistudio.google.com/apikey).
3. Point at Buddy's bar, open the settings (the gear), and paste the key under **API key**.

## Use

| To | Do this |
|---|---|
| Talk | Hold **Right Ctrl**, speak, let go |
| Type | Point at the bar and type |
| Correct it | Talk or type while it works |
| Answer its question | Click Yes or No, or say it |
| Stop it at once | **Ctrl+Alt+Backspace**, or Stop on the bar |
| Quit | Right-click the icon beside the clock |

The talk key, language, stop key, mouse speed and more are in the settings.

## Safety and privacy

- Buddy is made to ask before it sends, pays, deletes, installs or changes an account. That check can miss something, so watch it where it matters.
- When you ask for something, and after each step, **a picture of your screen goes to Google's Gemini**. With a free key, Google may use what you send to improve its products, and people may review it ([terms](https://ai.google.dev/gemini-api/terms)).
- It doesn't look into password managers, or into any app you add to its private list.
- Your key is kept in Windows Credential Manager. Transcripts and logs stay on your PC, in `%LOCALAPPDATA%\Buddy`.

## Limits

- It can click the wrong thing, or say something that isn't true. Check what matters.
- It remembers the conversation for a while, but doesn't learn about you yet. That is next.
- It can't use windows that run as administrator.
- With several monitors, it sees only the one you are working on. It needs the internet.

## Build it yourself

You need [Rust](https://rustup.rs) and Microsoft's C++ Build Tools.

```powershell
cargo run --release -p buddy-app --bin buddy              # run it
powershell -ExecutionPolicy Bypass -File package.ps1      # make target\BuddySetup.exe
```

| Crate | What it does |
|---|---|
| `buddy-app` | The program: ties everything together |
| `buddy-mind` | The brain: one AI that hears, sees and acts |
| `buddy-ui` | The bar and the settings |
| `buddy-see` | Looks at the screen |
| `buddy-win` | Everything that talks to Windows |
| `buddy-core` | Settings and shared parts |
| `buddy-setup` | The setup program |

How the brain works, and what was measured, is in [ONE_MIND.md](ONE_MIND.md).
