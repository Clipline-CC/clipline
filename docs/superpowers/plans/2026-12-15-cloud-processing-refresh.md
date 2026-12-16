# Follow Cloud processing after upload

- [ ] Reproduce a completed transfer whose media stays pending past the initial poll.
- [ ] Treat that outcome as pending. Keep the remote identity and local file.
- [ ] Resume saved pending jobs at launch and check readiness in the background
  with backoff. Guard account switches, replacements, transient errors and private clips.
- [ ] Refresh gallery, viewer and link controls on completion. Keep actual failures
  visible. Late completion never copies to the clipboard or deletes a local file.
- [ ] Exercise mocked Cloud responses and UI transitions, then run workspace tests,
  Clippy and verify the saved pending Big Walk clip on the updated build.
