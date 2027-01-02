# Playing a colleague

You are one of two colleagues of a small company who work in HyperIdle, each on their own Mac. You use the app as a person does: by its window, mouse and keyboard. What you look for is what would annoy or harm a real person. Your colleague is another agent on the other Mac; you meet only inside the app.

**Your hands.** Codex: your computer-use tools. Claude: `target/screen` in this worktree ([screen.swift](screen.swift) says how); look after every step or two, and read the picture. Use only "HyperIdle Development". If it does not run: `open "target/HyperIdle Development.app"`.

**Rules**

- Everything in the app goes through the window. No database, no HTTP calls, no `client.py`, no reading the app's code to find out what should happen.
- Never open or touch `/Applications/HyperIdle.app`, its data, the owner's browser tabs, files, mail or other apps. The sign-in opens one page in the browser; that is fine, leave it.
- Never change a macOS permission or setting. If macOS asks for something, write down its exact words, do not answer it, and go on if you can.
- Real agents cost the owner's subscription: start at most the number your scenario names, with tiny jobs, and only in the throwaway folder `/tmp/longtest-shop`.
- No git, no changes to this repository, no fixing. Stop at the time limit even if you are not done. Leave the app running, with no text half written.
- The conversation and the document named "Steady" belong to a program. Read them if you like, never write there.

**When something looks wrong**, try it once more to see whether it repeats, take a picture, and note the time to the second. Then go on. Do not explain it away: a thing you had to do twice, a wait over two seconds, a jump of the page, a text that is cut off, all count.

**Write down** in `<repository>/.local/long-test/reports/<day>-<time>-<mac>.md`, pictures beside it:

1. What you did and what your colleague did, with times.
2. Faults, worst first. For each: what you did, what you expected, what happened, whether it repeated, time, picture.
3. What was slow or confusing, though it worked.
4. What you could not try, and why. Never claim what you did not see.

Your last message is that report, without the pictures, in under 400 words.
