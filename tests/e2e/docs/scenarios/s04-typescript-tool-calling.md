# S4: Tool calling in TypeScript

- **Story:** A developer gives their own LLM app Keenable as a tool.
- **Starts with:** the docs-qa key, Node 20+, an LLM API key for the model the page uses.
- **Surfaces:** TypeScript SDK tool definitions and its tool-call runner, with an LLM.
- **Pages it should need:** `sdks` (TypeScript), the tool-calling section or recipe it links to.
- **Task:** "In a new TypeScript project, give an LLM the Keenable search and fetch tools with the Keenable SDK, ask it 'What is the latest stable Node.js version?', run its tool calls with the SDK and print the final answer."
- **Finish line:** The LLM calls a Keenable tool at least once, the SDK runs the call, and the final answer uses the results.
- **Grading:** `npm install keenable` (released) only. Tool definitions come from the SDK, not written by hand. The answer names a version and a source URL.
- **Cleanup:** none.
