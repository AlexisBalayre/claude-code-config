# `tool-result-size`

Fires on: `PostToolUse`

Warns the model when one tool result is large enough to crowd its context (10k characters for a verify log, 20k otherwise), with a hint for the next call.
Never cuts the result.
