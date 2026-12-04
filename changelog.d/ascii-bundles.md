### Changed

- CodeBot uses less memory: about 20 MB less in the main process and a few MB less in each window. The app code now has only plain (ASCII) characters, so the app keeps its loaded code with 1 byte per character instead of 2.
