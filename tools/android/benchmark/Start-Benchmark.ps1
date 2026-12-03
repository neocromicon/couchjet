param([Parameter(ValueFromRemainingArguments=$true)][string[]]$BenchmarkArguments)
$ErrorActionPreference = 'Stop'
& python (Join-Path $PSScriptRoot 'benchmark.py') @BenchmarkArguments
exit $LASTEXITCODE
