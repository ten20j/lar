# Media for the HomePods

Lar plays WAV files from this folder (`media_dir` in `plugins/airplay.yaml`). The files are not in
git: the siren clip is 8 MB and its license is unknown.

A WAV file must be 16-bit PCM, mono or stereo, 44,100 Hz, and at most 120 seconds long. Convert
anything else once, outside Lar.

Make `intruder.wav` from the MP3 (macOS):

    afconvert -f WAVE -d LEI16@44100 -c 2 ~/Downloads/intruder.mp3 intruder.wav

On Linux:

    ffmpeg -i intruder.mp3 -ar 44100 -ac 2 -c:a pcm_s16le intruder.wav

Speech for a message (macOS):

    say -o hello.wav --data-format=LEI16@44100 "Intruder alert"

Then put the file in this folder in the live config directory
(`~/Library/Application Support/Lar/media/`). Two sounds need no file: `builtin:tone` (440 Hz,
2 s) and `builtin:silence` (1 s). See `docs/airplay.md`.
