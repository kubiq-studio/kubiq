---
id: how-to-use-env-variables-and-secrets
title: Use env variables and secrets
summary: Set variables for every cell in a runbook, and keep a password in the keychain, not in the file.
keywords: [runbook, env, environment, secret, password, token, keychain, mask]
order: 120
related: [workbench-runbooks, guides-write-and-run-a-runbook]
---

Use this when many cells need the same variable, or a cell needs a password. A variable's value is plain text in the file. A secret's value is not in the file.

1. Press the settings button, **Runbook settings: environment, secrets and connections**.
2. Under **Environment**, press **Add variable**. Write a name such as `REGION` and a value such as `eu-west-1`. Every cell gets it.
3. Under **Secrets**, press **Add secret**. Write a name such as `DB_PASSWORD` and its value. The state beside the row reads **Saved on Save**.
4. Press **Save**. The file holds only the secret's name. Kubiq keeps the value in the system keychain on this machine.
5. Use the variable in a cell as `$REGION` or `$DB_PASSWORD`.

A secret is hidden as `•••` in the command you approve, and Kubiq masks it in the output and the log. To remove a saved value, press **Forget**. A cell will not run while a declared secret has no value. A changed variable or secret makes every cell *stale*.

An agent cannot set a secret or see its value. Never type a secret into **Environment**, because that value is in the file.
