# Frames from the C# app

`Program.cs` draws a few frames with the real C# effects and writes them to `../csharp-frames.json`. The test
`../csharp.rs` draws the same frames in Rust and compares them. To write the file again, from the root of the repository:

```bash
dotnet run --project crates/cs-lighting/tests/csharp -- crates/cs-lighting/tests/csharp-frames.json
```

This folder goes when the C# code goes. The JSON file can stay.
