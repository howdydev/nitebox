# Windows code signing (SignPath)

Release builds of `nitebox.exe` and `Nitebox-Setup-*.exe` are signed through
the SignPath Foundation open-source program. The publisher shown on Windows is
"SignPath Foundation". The policy page is https://nitebox.app/code-signing/.

`release.yml` signs only on version tags, and only once the repository
variable `SIGNPATH_ORGANIZATION_ID` exists. Until then releases stay unsigned.

## One-time setup (after SignPath approves the project)

1. In SignPath, under the organization, note the **Organization ID**.
2. Create the project with slug `nitebox`, linked to this GitHub repository
   (install the SignPath GitHub App on the repository if asked).
3. Add two artifact configurations:

   `exe`
   ```xml
   <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
     <zip-file>
       <pe-file path="nitebox.exe">
         <authenticode-sign/>
       </pe-file>
     </zip-file>
   </artifact-configuration>
   ```

   `installer`
   ```xml
   <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
     <zip-file>
       <pe-file path="Nitebox-Setup-*.exe">
         <authenticode-sign/>
       </pe-file>
     </zip-file>
   </artifact-configuration>
   ```
4. Use the signing policy with slug `release-signing` (manual approval on).
5. Create an API token for a submitter user.
6. In GitHub, Settings > Secrets and variables > Actions:
   - secret `SIGNPATH_API_TOKEN` = the token
   - variable `SIGNPATH_ORGANIZATION_ID` = the organization ID

## Each release

Push the tag as usual. The Windows job stops twice (app, then installer) and
waits up to an hour each time for the request to be approved in SignPath.
