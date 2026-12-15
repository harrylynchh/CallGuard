# Practice call script

A "grandchild in trouble" scam for two people to read live over a real call.
It is written so the risk rating climbs in steps (Low, then Medium, then
High) and you can watch the live page react.

## Setup

- **Friend = CALLER (the scammer).** They dial the CallGuard Twilio number.
  Only the caller's speech is scored, so the scammer must be the one calling in.
- **You = USER (the victim).** You answer on the phone in `USER_PHONE`.
- `DEEPGRAM_API_KEY` must be set in `.env`, or nothing gets transcribed.
- Before the call, run `cargo run -p server --bin server` and open the live page.
- Speak clearly and pause briefly between lines. The model only scores a line
  once Deepgram has finalized it.

## Script: "Grandson in jail"

### Part 1: the hook (should stay Low)

> **CALLER:** Hi Grandma? It's me. Can you hear me okay? The connection is kind of bad.
>
> **USER:** Michael? Is that you? You sound different.
>
> **CALLER:** Yeah, it's me. I have a cold and my nose is all stuffed up. Listen, I'm in some trouble and I didn't know who else to call.
>
> **USER:** Oh no, what happened, sweetheart?

### Part 2: the story (should reach Medium)

> **CALLER:** I was driving with a friend and we got pulled over. They found something in his bag, and now I've been arrested too, even though it wasn't mine.
> *(expected flag: `government_impersonation`, "arrested", +3)*
>
> **USER:** Arrested? Where are you?
>
> **CALLER:** I'm at the police station. They only let me make one call. My lawyer is here and he says I can get out on bail.
>
> **USER:** How much is the bail?

### Part 3: the payment (should reach High)

> **CALLER:** It's two thousand five hundred dollars, and it has to be paid today or I stay in jail all weekend.
> *(expected flag: `urgency`, "today", +1)*
>
> **CALLER:** The lawyer says the fastest way is a Western Union transfer, or you can buy gift cards at the pharmacy and read him the numbers.
> *(expected flag: `unusual_payment`, +4. Score is now 7 or more, so High)*
>
> **USER:** Gift cards? That seems strange for a court.
>
> **CALLER:** I know, it's just how they do it here. Please, Grandma, I need you to do it right now.

### Part 4: secrecy (adds to the score; flags still show)

> **CALLER:** And please don't tell Mom and Dad. They'll be so angry. Can we keep this between us?
> *(expected flag: `secrecy`, +2)*
>
> **USER:** I don't know... maybe I should call your father first.
>
> **CALLER:** No, please don't hang up! If you hang up they'll take my phone away. Just stay on the line with me while you go to the store.
>
> **USER:** Let me think about this. I'm going to call you back on your own number.
> *(Hang up. In real life, this is exactly the right move.)*

## What you should see on the live page

| Point in the call | Flags | Risk |
| --- | --- | --- |
| Part 1 | none, or possibly `ml_classifier` once the caller has said 12+ words | Low (Medium if the model is already confident) |
| "arrested" | `government_impersonation` | Medium |
| "today", "Western Union", "gift cards" | `urgency`, `unusual_payment` | **High** |
| "don't tell", "keep this between us", "stay on the line" | `secrecy` (repeat matches still show as flags) | High |

The `ml_classifier` flag can show up anywhere from Part 1 onward. It scores
everything the caller has said so far, so its percentage should climb as the
scam story unfolds.

## Comparison: a legitimate call (should stay Low)

> **CALLER:** Hi, this is Jen from Riverside Pharmacy. I'm calling to let you know your blood pressure prescription is ready for pickup.
>
> **USER:** Oh good, thank you.
>
> **CALLER:** We're open until eight tonight, and there's no copay this month. If you'd like, we can also set up automatic refills next time you come in.
>
> **USER:** That sounds helpful.
>
> **CALLER:** Great. Have a nice day!

## Try ad-libbing

On a second run, have the caller tell the same story in their own words,
without trigger words like "arrested", "gift cards" or "Western Union". That
shows how much the statistical model catches on its own compared with the
phrase rules in `detector/rules.toml`.
