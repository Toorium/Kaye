# Kaye's privacy page

*Draft, not in effect yet.*

Kaye is a program that runs on your computer. It has no servers of its own, no ads and no tracking, and nobody at Kaye can see your projects or your Roblox account.

## What signing in with Roblox shares

You sign in on Roblox's own page in your browser. Kaye never sees your password. Roblox then gives the copy of Kaye on your computer:

- your Roblox user ID and username, to show who's signed in and to upload as you
- permission to download meshes, pictures and animations you can use, so your rigs look right
- permission to upload, for when you publish an animation or upload a model

Kaye uploads only when you press Publish or Upload.

## What's kept, and where

Your user ID, username and the token that keeps you signed in stay on your computer. On Windows they're in Credential Manager, and on a Mac in your Keychain. An API key, if you use one, is kept the same way.

Your projects, settings and backups are files on your computer. Meshes and pictures from Roblox are kept there too, so they don't have to download again.

## What Kaye connects to

- **Roblox**, for signing in, your groups, downloads and uploads. [Roblox's privacy policy](https://en.help.roblox.com/hc/en-us/articles/115004630823) covers what Roblox does with that.
- **GitHub**, to check for a newer version when Kaye opens, and to download it. GitHub sees your internet address, as with any website.
- **AI apps on your own computer**, only if you turn that on in Preferences. What those apps do with what they see is up to them.

## Signing out

Press **Sign Out** in **Edit > Preferences > System**. That deletes the sign-in from your computer and tells Roblox to end it. You can also remove Kaye from the connected apps in your Roblox account settings.

## Questions

[Open an issue](https://github.com/Toorium/Kaye/issues) on Kaye's page. Issues are public, so leave out anything private.
