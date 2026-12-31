<#
.SYNOPSIS
    Downloads every model that Bolo offers, one after the other, and looks whether
    it works. About 13 GB, so better on a computer with a fast connection.

.EXAMPLE
    .\tests\models.ps1 -Cli .\target\release\bolo-cli.exe
#>
param([Parameter(Mandatory)][string]$Cli)

$ErrorActionPreference = 'Stop'
$Cli = (Resolve-Path $Cli).Path
$folder = Join-Path ([IO.Path]::GetTempPath()) "bolo-models-$PID"
New-Item -ItemType Directory -Force $folder | Out-Null

# The one model without any Urdu gets a sentence from Windows' own voice.
$english = Join-Path $folder 'english.wav'
Add-Type -AssemblyName System.Speech
$voice = New-Object System.Speech.Synthesis.SpeechSynthesizer
$voice.SetOutputToWaveFile($english)
$voice.Speak('The quick brown fox jumps over the lazy dog.')
$voice.Dispose()
$urdu = Join-Path $PSScriptRoot 'audio\roman-urdu.flac'

$speech = [ordered]@{
    'hinglish-swift'      = $urdu, 'pakistan'
    'roman-urdu-turbo'    = $urdu, 'pakistan'
    'roman-urdu-turbo-q4' = $urdu, 'pakistan'
    'roman-urdu-turbo-q8' = $urdu, 'pakistan'
    'hinglish-apex'       = $urdu, 'pakistan'
    # In the script of the language it has heard.
    'whisper-turbo'       = $urdu, 'پاکستان|पाकिस्तान|pakistan'
    'parakeet-v3'         = $english, 'fox'
    # Telegram's small models.
    'tinyasr-english'     = $english, 'fox'
    'tinyasr-urdu'        = $urdu, 'پاکستان'
}
$sentence = 'kal subah das baje client ke sath meeting hai to laptop saath le aana'
# "Clean" gives a capital letter and leaves every word as it was said. LFM3 adds a
# comma and a capital after "subah".
$cleaned = '^Kal subah,? ([Dd]as|10) baje client ke sath meeting hai,? to laptop saa?th le aana'
$language = 'qwen3.5-0.8b', 'qwen3.5-2b', 'qwen3.5-4b', 'lfm3-1.7b'
# Models that only clean up English. The speaker corrects themselves on the way.
$cleanup = 's1-mini', 'quill-0.8b', 'quill-2b', 'flowscribe-350m', 'mumble-cleanup'
$spokenEnglish = 'so um i need to send the the report by friday no wait thursday'
$tidied = '^(So,? )?I need to send the report by '

$messages = Join-Path $folder 'messages.txt'
function Invoke-Bolo {
    $ErrorActionPreference = 'Continue'
    (& $Cli --data $folder @args 2>$messages) -join ' '
}
function Set-Models([string]$speech, [string]$language) {
    $config = @{
        version = 2
        speech  = @{ model = $speech }
        # Whether it works, not how fast it is on this computer.
        llm     = @{ model = $language; timeout_ms = 120000 }
    }
    $config | ConvertTo-Json | Set-Content (Join-Path $folder 'config.json') -Encoding ascii
}
function Write-Result([string]$id, [bool]$good, [string]$answer) {
    '{0,-20} {1,-7} {2}' -f $id, $(if ($good) { 'ok' } else { 'FAILED' }), $answer
    if (-not $good) { Get-Content $messages | ForEach-Object { "    $_" } }
}

[Console]::OutputEncoding = [Text.Encoding]::UTF8
$failed = @()
try {
    foreach ($id in $speech.Keys) {
        Invoke-Bolo models --install $id | Out-Null
        Set-Models $id ''
        $audio, $expected = $speech[$id]
        $heard = Invoke-Bolo transcribe $audio --print
        $good = $heard -match $expected
        if (-not $good) { $failed += $id }
        Write-Result $id $good $heard
        Invoke-Bolo models --remove $id | Out-Null
    }
    foreach ($id in $language) {
        Invoke-Bolo models --install $id | Out-Null
        Set-Models '' $id
        $written = Invoke-Bolo rewrite --mode clean $sentence
        $good = $written -cmatch $cleaned
        if (-not $good) { $failed += $id }
        Write-Result $id $good $written
        # For comparison with the models below.
        '{0,-20} {1,-7} {2}' -f '', 'English', (Invoke-Bolo rewrite --mode clean $spokenEnglish)
        Invoke-Bolo models --remove $id | Out-Null
    }
    foreach ($id in $cleanup) {
        Invoke-Bolo models --install $id | Out-Null
        Set-Models '' $id
        $written = Invoke-Bolo rewrite --mode clean $spokenEnglish
        $good = $written -cmatch $tidied
        if (-not $good) { $failed += $id }
        Write-Result $id $good $written
        # Not their language: only punctuation and capitals at the start may change,
        # otherwise the words come back as they were said.
        '{0,-20} {1,-7} {2}' -f '', 'Urdu', (Invoke-Bolo rewrite --mode clean $sentence)
        Invoke-Bolo models --remove $id | Out-Null
    }
} finally {
    Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
}
if ($failed) { throw "These do not work: $($failed -join ', ')" }
exit 0
