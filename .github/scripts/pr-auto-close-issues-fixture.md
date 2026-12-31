# Fixture for the merge-time issue closer parser

More than ten closing lines, mixed keywords, optional colons, mixed case.

Closes #101
closes #102
CLOSE #103
Closes: #104
close: #105
Fixes #106
fixes #107
FIX #108
Fixes: #109
fixed #110
Resolve #111
resolves #112
RESOLVED #113
Resolves: #114
Closed #115
Fixed #116

Fixes #201, #202

See this fenced example that must be ignored:

```
Closes #99999
Fixes #88888
```

```markdown
Closes #66666
```

Cross-repo must be ignored:
Closes octocat/Hello-World#1
Fixes SurmountSystems/other-repo#77777

This is not a closing keyword:
Mentions #55555 in passing.
Unclosed discussion about #44444.
