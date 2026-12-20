# An iPhone app, and iCloud as the way to it

What was found out in June 2026 for an app on the iPhone that shows what the Macs used. Nothing of it
is built. Computers will sync in another way, which Linux can use too
([`core-design.md`](../core-design.md#one-record-format-and-sync-later)); this is what will matter if
an iPhone app comes.

## What an iPhone can't do

1. **It has nothing to count.** What Claude Code did is in files on the computer where it ran. The
   phone can only show what a computer gave it.
2. **It can't keep itself up to date.** iOS gives an app in the background no reliable time of its own
   (`BGAppRefreshTask` comes when iOS likes, often hours apart), and without a server of ours nobody
   can wake it. While every Mac is off, what it shows gets old. It has to say so ("updated 3h ago,
   Mac offline") and never look live.
3. **A widget has about 30 MB.** It can't read a history. So a computer writes one small summary for
   it: the windows with the *moment* at which they reset, today's totals, the top projects. The phone
   counts down by itself.

## If it is iCloud

- **`CKSyncEngine` with records of our own,** not SwiftData's mirroring, which knows no unique keys:
  the same request from two Macs would be there twice.
- **A record's name comes from what it is about** (a request's id; a limit, its window and the reading's
  time), so that two computers that saw the same thing write the same record.
- **Only what never changes goes into it.** The day depends on the time zone and a project's name on
  its folder: each device works them out itself, or two computers would overwrite each other for ever.
- **What a released app has in the production schema stays for good.** Nothing can be taken out of it.
- **The person's iCloud can be full or signed out,** so it is no backup.

## A login on the phone

A phone that asks about limits itself would need a login, and in iCloud that is a risk: with Advanced
Data Protection off, which is the default, Apple has the keys of `encryptedValues`. Nothing Pacer
could do would end a login that got away. The core's rule is simpler: logins never leave the computer
they are on.

## Not known

Whether an app that is signed with a Developer ID, notarized and *has the iCloud entitlement* with its
provisioning profile makes macOS ask for "access data from other apps" at each start again
([`tcc-app-management.md`](tcc-app-management.md)). That has to be tried before anything is built.
