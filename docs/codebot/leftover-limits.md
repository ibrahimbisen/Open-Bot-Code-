# Everyone's leftover

The usage page shows, for each person, the leftover 5-hour and weekly limit of that person's own
provider accounts. It reminds the person once for each reset window when the rule matches (default:
more than 50% left and a reset within 36 hours), and it starts the person's low-priority jobs on the
same account. The code is in `src/main/leftover-limits/`.

## One account, one person

The provider terms allow each person's agents to use only that person's own subscription (see
[../provider-terms.md](../provider-terms.md)). The service never moves work to another account:

- `LeftoverService.ownAccount(person, agent)` returns an account only if the agent's account, its
  pending account, every backup model account and every account of a shared pool for those providers
  belong to the person. Otherwise the job is refused with "not your own account".
- The Claude API key account is never shown or used.
- `bun run test:leftover-limits` checks this for two people.

## Hooks for other work

`createLeftoverHost` in `leftover-host.ts` takes three optional hooks.

| Hook | Default | Use |
| --- | --- | --- |
| `accountsOf(person, known)` | `personHoldsOwnAccounts`: the owner holds the host accounts, and each member holds the accounts that the member signed in to on the host (`person-accounts.ts`, set by `HostBorrowService`) | Give a person other accounts |
| `personPool(personKey, provider)` | The host pool for everyone | The app passes the member's own pool: the member's connected accounts when the member's pool is on, else none. Admins use the host pool |
| `startJob({ personKey, agentId, prompt, account })` | `agents.startTask` as the person | Start the job in another way, but keep `account` |

`ownerHoldsHostAccounts` (the owner holds every host account, members hold none) is the result when
no member has an own account. The own pool rule of a person in computer sharing has the same shape,
default and limits as the leftover settings (`PersonPoolRule` is `minLeftPercent` and
`resetWithinHours` of `LeftoverSettings`).

The Auto computer choice (`packages/ui/src/features/servers/machine-pick.ts`) picks a computer when
someone creates a new agent. A leftover job runs on an agent that already exists, and its account
is on the computer of that agent, so the job does not use the picker. To run jobs on a picked
computer later, pass a `startJob` hook that starts the job there with the same person's account on
that computer.
