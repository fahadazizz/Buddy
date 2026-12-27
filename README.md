<p align="center"><img src="assets/logo.svg" width="96" alt=""></p>
<h1 align="center">Buddy</h1>
<p align="center">Talk to your Windows PC, and it does the work.</p>

Buddy is a small bar at the top of your screen. Hold a key and say what you want. It hears you, looks at your screen, and uses the mouse and keyboard to do it, in any app. You can correct it while it works.

> "Open YouTube and find a good cooking video."
> "How much memory does this PC have?"
> "No, the other folder."

It remembers what you tell it and how you corrected it, and can use commands for files and calculations. It is useful, and it still makes mistakes: see [Limits](#limits).

## Install

You need Windows 11, a microphone if you want to talk, and an AI key, which is free.

1. Download **BuddySetup.exe** from the [latest release](https://github.com/fahadazizz/Chuddy-Buddy/releases/latest) and run it. It needs no administrator rights. The program isn't signed yet, so Windows may warn you: choose **More info**, then **Run anyway**.
2. Get your free key at [Google AI Studio](https://aistudio.google.com/apikey).
3. Point at Buddy's bar, open the settings (the gear), and paste the key under **API key**.

## Use

| To | Do this |
|---|---|
| Talk | Hold **Right Ctrl**, speak, let go |
| Type | Point at the bar and type |
| Correct it | Talk or type while it works |
| Answer its question | Click Yes or No, or say it |
| See or delete what it remembers | Settings, **Memory** |
| Stop it at once | **Ctrl+Alt+Backspace**, or Stop on the bar |
| Quit | Right-click the icon beside the clock |

The talk key, language, stop key, mouse speed and more are in the settings.

## Private by design

- **No Buddy server, no account, no tracking.** Buddy runs on your PC and collects nothing. All the code is here to read.
- **Your own AI key.** Buddy talks straight from your PC to the AI (Google's Gemini) with your key, which Windows keeps safe in Credential Manager.
- **It only looks when you ask.** To do what you asked, it sends the AI your words and a picture of the screen, at the start and after each step. Shortly after, it goes over what was said and done once more, to learn from it (you can turn that off). Otherwise nothing is sent. Google's [terms](https://ai.google.dev/gemini-api/terms) say how it handles this data; they differ for free and paid keys.
- **Private apps stay private.** Password managers are blacked out in every picture, and so is any app you add in the settings.
- **You have the last word.** Buddy is made to ask before it sends, pays, deletes, installs or changes an account, and one key stops it at once.

## Limits

- It can click the wrong thing, or say something that isn't true. Check what matters.
- Long jobs with many steps in one app, such as a photo editor, often fail.
- What it learns about you is only as good as what it was told. See and delete it under Settings, Memory.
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
