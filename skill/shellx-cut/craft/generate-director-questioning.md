# Generate director questioning

Prepare a brief for the Generate panel or an authorized direct MCP client.
Brokered Agent Chat can clarify the brief and give it back to the user. It
cannot call `generate.storyboard`, even to request a plan.

## Rule

Ask at most one focused question per turn.

## Field Order

1. purpose
2. audience
3. platform
4. duration
5. core message
6. asset strategy
7. tone
8. constraints

## Protocol

- Read the user's request and current project context first.
- Mark each field as stated, inferred, or missing.
- Ask only the highest-value missing field.
- Use choices only for one field at a time.
- Do not ask for fields the user already supplied.
- Infer only low-risk details and label them as inferred in the brief.
- Narrow vague adjectives only when a scene decision depends on them.
- Stop asking when no missing field would change a scene decision.

## Handoff

In Agent Chat, give the user a brief they can paste into Generate. Include the
original request, the answers, any assumptions and any missing fields.

The user can then open a project, select **Storyboard** in the **Generate**
panel, paste the brief into **Brief**, and choose **Plan**. Review any
questions or warnings before proceeding.

## Authorized direct MCP only

With a project open, call `generate_storyboard` (the MCP tool for
`generate.storyboard`). Put the original brief in `input` and the structured
field answers in `answers`. Use `policy: "plan"` to review the plan without
changing the timeline.

```json
{
  "input": "Create an onboarding video for new customers",
  "policy": "plan",
  "answers": {
    "audience": {"value": "new customers", "source": "stated"},
    "platform": {"value": "youtube", "source": "inferred"}
  }
}
```
