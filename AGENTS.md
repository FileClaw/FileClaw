# FileClaw releases

When preparing a version bump, include `tools/release-notes/vX.Y.Z.md` in the
version commit. Review changes since the previous release, including direct
pushes. Follow the style of `tools/release-notes/v0.2.1.md`.

- Write a single flat Markdown list, one change per line starting with `- `.
- Use plain language and start each item with a verb. Include upgrade advice
  in the relevant bullet and link related pull requests when available.
- Omit introductions, summaries, subheadings and routine build details.
- The workflow adds the Changes heading and full changelog link.
  Preview with `tools/release-notes.sh vX.Y.Z` after tagging locally.

Without a version-specific file, the workflow uses commit subjects. A commit
can supply one or more plain-language `Release-note: ...` trailers instead,
or `Release-note: skip` for internal work.
