# Retry a recorder that fails to start

On December 25 a League match was not recorded. One second after the game window appeared, screen capture failed with `The parameter is incorrect. (0x80070057)`. Clipline starts a recorder only when the detected window changes, so it never tried again during that match. The cause of the error itself is unknown.

- [ ] Reproduce in runtime tests: a recorder that ends without ever recording leaves the game unrecorded.
- [ ] Retry after 1, 2, 4, 8, 15 and 30 seconds while the same game is active and recording is still wanted. Drop the retry when the game, the settings or the user's choice changes.
- [ ] Hold the error message until the retries run out. Then show a notification, because the game usually covers the window.
- [ ] Start the count again after a successful start or in a new game. Leave errors after recording has started, manual starts without a game and the storage limit as they are.
