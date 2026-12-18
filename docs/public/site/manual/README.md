# ShellX Cut manual source

This directory is the canonical source for the ShellX Cut web manual and its
Cut-owned assets. Keep the `data-app-version` marker in `cut/index.html` equal
to the documented desktop version. The release status and published version should
match the same build's `schema/verbs.json`.

The shared manual theme is vendored here so the Cut page can be checked from
the project checkout. The deployed documentation site may aggregate sibling
product manuals around this page; those sibling manuals remain owned by their
respective projects.

For each release, update this existing HTML and its feature descriptions in
`manual.js`. Run `node scripts/generate-manual-content.mjs` to update the
shared script and stylesheet content-hash URLs in the page and regenerate
`ui/src/manual/content.generated.json` for text parity with the already shipped
read-only help panel. Its `--check` mode detects stale URLs.

Use real screenshots from the documented installed release. When replacing an
interface-map PNG, update its cache query and the independently reviewed target
atlas and highlight coordinates together. Use
versioned filenames for static Polished, Agent Chat and Agent control examples.
