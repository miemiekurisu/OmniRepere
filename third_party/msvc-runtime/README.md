# MSVC runtime

`tools/gui-verify/Package.ps1` copies the x64 MSVC C/C++ runtime DLLs beside
`OmniRepere.exe` so the extracted folder starts on a clean Windows install
that has no VC++ 2015-2022 Redistributable. The packaging script resolves the
files from the build machine's Visual Studio installation, preferring the
`Microsoft.VC143.CRT` family, and writes `MSVC-RUNTIME-PROVENANCE.txt` with
the exact source directory and file versions.

`LICENSE-MSVC-Redistributable.txt` ships in the application archive as the
redistribution declaration for those Microsoft files.
