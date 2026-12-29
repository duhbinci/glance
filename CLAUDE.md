# Glance

## Model roles

Use this split of work whenever a task is large enough to delegate:

| Role | Model |
| --- | --- |
| Orchestrate (coordinate the work, talk to the user, hand off between roles) | Claude Sonnet 5.6 |
| Plan, and any complex task | Claude Opus 5.6 |
| Less complex tasks, design | Claude Sonnet 5.6 |
| Write code, easy tasks | DeepSeek through OpenCode |
| Review code | Claude Opus 5.6, medium effort |

Run one agent per task. Track tasks in [MILESTONES.md](MILESTONES.md) (epics) and [TODO.md](TODO.md) (stories and subtasks), and update both as soon as anything small is finished.
