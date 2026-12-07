# GitHub App sign-in

Register a public development GitHub App and enable Device Flow. Grant the app only the repository permissions needed by the workflows you want to test. Install it on the disposable account or organization and select the repositories it should access. Enter its public **Client ID** in gitRUST or supply `GITRUST_GITHUB_CLIENT_ID` at build time. gitRUST opens the authorization page in the default browser. Complete the device-code approval there. [GitHub App device flow](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app)

As an advanced option, enter a fine-grained personal access token in GitHub Accounts. Limit its owner, repository selection, expiration, and permissions to the task. For example, clone needs repository read access. Authorization and organization restrictions still apply after the account profile has been verified. [Managing personal access tokens](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens)

## Session lifecycle

- **Disconnect** removes the local session and its workspace bindings. It makes no request to change authorization on GitHub.
- **Reconnect** is required after GitHub rejects an expired or revoked session. gitRUST stores each successfully rotated pair together. If GitHub requires a client secret for a refresh, use device authorization again. No developer secret is needed for the Device Flow.
- **Manage remote authorization** opens the corresponding GitHub settings. For a GitHub App, choose **Authorized GitHub Apps** and revoke the app. For a PAT, revoke the individual token. [GitHub App authorization and revocation](https://docs.github.com/en/apps/using-github-apps/reviewing-and-revoking-authorization-of-github-apps)
- Linux restores only unlocked Secret Service records on startup. On macOS, use **Load saved accounts** to explicitly allow Keychain access. The app keeps temporary sessions in memory when secure storage is unavailable.

The browser-based OAuth App flow remains available under **Advanced settings** with separately provisioned credentials.

## Clone a repository

Choose **File → Clone repository**. With a connected account, **GitHub** opens by default. Filter the loaded repositories by owner or name, select a repository, and choose the local destination. Use **Load more** to add another page to the filter or **Refresh** to start a fresh list. Private repositories require access through the connected account.

Use **URL** in the same window for HTTPS or SSH, with or without a connected GitHub account.

## Release verification

Run the provider loopback tests and the Linux vault fixture in an isolated D-Bus session with a disposable keyring. Verify Windows Credential Manager and macOS Keychain on their native systems. For a live release check, use an explicitly authorized disposable account and organization. Exercise personal, private, and organization repository access with Device Flow and PAT, then check reconnect, disconnect, and remote revocation. Record the result without writing credentials or account-specific private data into the repository.
