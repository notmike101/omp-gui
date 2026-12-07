param([string]$Path)
[Console]::WriteLine('Fixture external terminal ready')
[Console]::WriteLine("Fixture external terminal PID=$PID")
$answer = [Console]::ReadLine()
if ($null -eq $answer) { exit 3 }
[IO.File]::WriteAllText($Path, $answer)
