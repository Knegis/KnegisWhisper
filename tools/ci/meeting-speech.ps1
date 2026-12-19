# Fictional, local-only recognizer fixtures. Uses an installed Windows voice,
# never a microphone or a recording from an application profile.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\target\meeting-speech'))
[void][System.IO.Directory]::CreateDirectory($root)
$ffmpeg = (Get-Command 'ffmpeg.exe' -CommandType Application -ErrorAction Stop).Source
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$voiceType = [Windows.Media.SpeechSynthesis.SpeechSynthesizer,Windows.Media.SpeechSynthesis,ContentType=WindowsRuntime]
$audioType = [Windows.Media.SpeechSynthesis.SpeechSynthesisStream,Windows.Media.SpeechSynthesis,ContentType=WindowsRuntime]
$taskMethod = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Length -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
} | Select-Object -First 1

function Write-MeetingSpeech {
    param([string]$Language, [string]$Text, [string]$Stem)
    $speaker = $voiceType::AllVoices | Where-Object Language -eq $Language | Select-Object -First 1
    if ($null -eq $speaker) { throw "Install a Windows $Language speech voice to run the local language test." }
    $source = Join-Path $root "$Stem-source.wav"
    $dest = Join-Path $root "$Stem.wav"
    $synth = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::new()
    try {
        $synth.Voice = $speaker
        $task = $taskMethod.MakeGenericMethod($audioType).Invoke($null, @($synth.SynthesizeTextToStreamAsync($Text)))
        if (!$task.Wait(30000)) { throw "Local speech synthesis timed out." }
        $stream = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($task.Result)
        try {
            $file = [System.IO.File]::Create($source)
            try { $stream.CopyTo($file) } finally { $file.Dispose() }
        } finally { $stream.Dispose() }
    } finally { $synth.Dispose() }
    & $ffmpeg -v error -nostdin -y -i $source -af "apad=pad_dur=1.0" -ar 16000 -ac 1 -c:a pcm_s16le -map_metadata -1 -bitexact $dest
    if ($LASTEXITCODE -ne 0) { throw "Could not convert $Stem to mono PCM." }
    Write-Output "$Stem $($speaker.DisplayName) $((Get-Item -LiteralPath $dest).Length) bytes"
}

Write-MeetingSpeech 'sv-SE' 'Vi har bestämt att nästa möte blir på fredag. Anna skickar inbjudan till alla i morgon.' 'swedish'
Write-MeetingSpeech 'en-US' 'We decided to publish the report on Monday. James will send the updated budget to the team tomorrow.' 'english'
Write-MeetingSpeech 'sv-SE' 'Tack för idag. Vi behöver också boka ett rum för presentationen nästa vecka.' 'swedish-return'
