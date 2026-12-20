# FileClaw releases

When preparing a version bump, include `tools/release-notes/vX.Y.Z.md` in the
version commit. Review the actual changes since the previous release, including
direct pushes. Use `tools/release-notes/v0.2.1.md` as a style example.

- Lead with the change users are most likely to notice. Group related changes
  under short headings and explain what users can now do or what was fixed.
- Mention upgrade steps, changed defaults and trade-offs where relevant.
- Leave out build details, internal refactors and routine dependency updates.
- Write only the Markdown body. The workflow adds the title and changelog link.
  Preview the result with `tools/release-notes.sh vX.Y.Z` after tagging locally.

For releases without a version-specific file, the workflow groups commit
subjects by topic. A commit can supply one or more plain-language
`Release-note: ...` trailers instead, or `Release-note: skip` for internal work.
