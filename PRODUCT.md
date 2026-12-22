# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

- **Public site:** any PSO player who finds the server, including newcomers who have never played online. They want to
  see whether anyone is on, get an account, connect, and look up quests and items while they play.
- **Admin console:** the person running the server, mostly on a desktop PC, often with the game open beside it.

## Product Purpose

Rappy Server is a private server for PSO. Its public site gets players registered and connected and shows what is
happening. Its admin console lets the operator run the server without the command line.

## Operating Context

- Players keep the public site open next to the game, on a PC or a phone.
- The operator watches the console, acts on players, edits the config and reads the log.
- Both are served by the server program itself, often on a home connection without internet access to other sites.

## Capabilities and Constraints

- No build step and no outside requests: plain HTML, one shared stylesheet, one small script per site.
- The public site must work without scripts. Its Content-Security-Policy allows no inline styles or scripts.
- Serial numbers, addresses and guild cards never appear on public pages. An access key is shown once.
- Player and admin text is always shown as text, never as HTML.

## Brand Commitments

- The Dracula colour palette, the blue Rappy icon and the server's own configured name.
- Simple, short wording without filler.
- Fan wikis are credited on every public page.

## Product Principles

- A newcomer can get from the first page to playing without asking anyone.
- What needs the operator's attention comes before what is merely interesting.
- Every action says what happened.

## Accessibility & Inclusion

Keyboard use, visible focus and readable contrast (WCAG 2.2 AA) on both sites.
