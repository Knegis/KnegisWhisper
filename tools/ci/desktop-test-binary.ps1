# Find the freshly built executable even when several build configurations
# share a target directory. Does not select a binary by name or timestamp.
function Get-DesktopTestBinary {
    param([switch]$Offline, [string]$Profile = 'ci')
    $build = @('test', '--no-run', '--profile', $Profile, '--locked', '-p',
        'knegiswhisper', '--lib', '--features', 'tauri-test', '--message-format',
        'json-render-diagnostics')
    if ($Offline) { $build += '--offline' }
    $artifacts = @(& cargo @build | ForEach-Object {
        if ($_ -match '"executable":"[^"]+' -and $_ -match '"compiler-artifact"') {
            $entry = $_ | ConvertFrom-Json
            if ($entry.target.name -eq 'knegiswhisper_lib' -and $entry.profile.test) {
                $entry.executable
            }
        }
    })
    if ($LASTEXITCODE -ne 0 -or $artifacts.Count -ne 1) {
        throw 'Expected a single desktop library test executable.'
    }
    return $artifacts[0]
}
