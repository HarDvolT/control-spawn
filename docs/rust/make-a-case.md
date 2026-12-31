# Making and sharing a case picture

This guide shows how to make a `.cscase` file for Control Spawn. The rules below come from `crates/cs-scene-file`. That crate checks the whole file before showing any of it. One failed check refuses the whole case.

## 1. What a case file is

A `.cscase` file is a zip. At its root is `scene.json`. The rest are the pictures named by `scene.json`. The zip may contain folders.

Here is a small complete drawn case. The zip holds these files:

```text
mira-tower.cscase
  scene.json
  black/base.png
  black/front.png
  black/front-map.png
```

The `scene.json` inside it is:

```json
{
  "schema": 1,
  "id": "mira-tower",
  "name": "Mira tower",
  "kind": "drawn",
  "author": "Mira",
  "licence": "Share with credit",
  "size": [1600, 1200],
  "choices": { "colour": ["black"] },
  "looks": [
    {
      "when": { "colour": "black" },
      "base": "black/base.png",
      "layers": [
        {
          "follows": "fans.front",
          "mask": "black/front.png",
          "leds": "black/front-map.png"
        }
      ]
    }
  ],
  "labels": [
    { "part": "fans.front", "at": [0.35, 0.42] }
  ]
}
```

All picture paths are relative to the zip root and use `/` between folder parts. The reader looks them up with exact case. `black/base.png` must be spelled that way in the zip. `black/front-map.png` must be a valid PNG and must also follow the LED map rules in section 3.

## 2. Every field of scene.json

`scene.json` must be UTF-8 text of at most 262,144 bytes (256 KiB). It must be one JSON object. Objects and lists may be nested at most 8 levels deep. A UTF-8 byte order mark at the start is allowed. Unknown fields are ignored. The reader checks `schema` first. Duplicate known fields are refused.

A drawn case uses the common fields and the drawn fields. A photo case uses the common fields and the photo fields. Fields for the other kind are ignored.

### Common fields

| Field | Needed | Meaning | Limits |
|---|---|---|---|
| `schema` | Yes | File format version. | Must be the integer `1`. A number above `1` is refused with a message to update the app. Any other value is refused. |
| `id` | Yes | Short machine name for the case. | Lowercase a to z, digits and `-` only. Not empty. At most 64 characters. Not a Windows device name such as `con`, `nul` or `com1`. |
| `name` | Yes | Display name. | Not blank. At most 80 characters. No control or hidden characters. |
| `author` | No | Author shown with the case. | If present, same text rules as `name`: not blank, at most 80 characters, no control or hidden characters. |
| `licence` | No | Licence text shown with the case. | If present, same text rules as `name`: not blank, at most 80 characters, no control or hidden characters. |
| `kind` | Yes | Kind of case. | Exactly `drawn` or `photo`, in lowercase. |
| `size` | Yes | Width and height of the finished picture in pixels. | Exactly two integers, each from 1 to 4096. The reader does not compare this with the picture files. |
| `labels` | No | Labels to place on the picture. Defaults to an empty list. | At most 32 labels. Each label needs `part` and `at`. |

Each label has these fields:

| Field | Needed | Meaning | Limits |
|---|---|---|---|
| `labels[].part` | Yes, in each label | Part of the PC the label names. | One of the role values listed below. |
| `labels[].at` | Yes, in each label | Place on the picture as `[x, y]`. | Two finite numbers, each from 0 to 1 inclusive. They are fractions of the picture width and height. |

Role values are used by `labels[].part` and by `follows`. They are:

`fans.front`, `fans.back`, `fans.top`, `fans.bottom`, `cooler`, `memory`, `gpu`, `board`, and `strip.1` through `strip.16`.

A role is exact and case sensitive. Unknown roles are refused. `strip.0`, `strip.01` and `strip.17` are refused. A role names a part in the user's own settings, so a shared case never carries real hardware names.

### Drawn case fields

Add these fields when `kind` is `drawn`.

| Field | Needed | Meaning | Limits |
|---|---|---|---|
| `choices` | No | Options offered for this case. It maps a choice name to its values. Defaults to an empty object. | At most 8 choices. Each choice name and each value uses lowercase a to z, digits and `-` only. They are not empty, are at most 64 characters, and are not Windows device names. Each choice has 1 to 8 values. Values in one choice must be distinct. Duplicate choice names are refused. |
| `looks` | Yes | One entry for each combination of choices that has pictures. | 1 to 32 looks. Every look must pick one value for every choice. Two looks cannot pick the same combination. Not every combination needs a look. |
| `looks[].when` | No, only when `choices` is empty | The choice values this look uses. | Defaults to an empty object. Must contain exactly one declared value for every choice in `choices`. No other keys are allowed. If `choices` is empty, omit it or use `{}`. |
| `looks[].base` | Yes, in each look | Path to the base picture. | A PNG or JPEG path. The path must be valid and the file must exist at that exact path. |
| `looks[].layers` | No | Lighting layers to draw over the base. Defaults to an empty list. | At most 32 layers per look. |
| `looks[].layers[].follows` | Yes, in each layer | Role the layer follows. | One of the role values above. |
| `looks[].layers[].mask` | Yes, in each layer | Path to the mask picture. | A PNG or JPEG path. The path must be valid and the file must exist at that exact path. No size or colour requirement is checked. |
| `looks[].layers[].leds` | No | Path to the LED map that assigns each pixel to a light. | Must name a PNG, not a JPEG. The path must be valid and the file must exist at that exact path. The file must follow the LED map rules in section 3. Without it, the layer can use one colour. |

### Photo case fields

Add these fields when `kind` is `photo`.

| Field | Needed | Meaning | Limits |
|---|---|---|---|
| `base` | Yes | Path to the photo picture. | A PNG or JPEG path. The path must be valid and the file must exist at that exact path. |
| `darken` | No | How much the photo is darkened before lights are drawn. Defaults to 0. | A finite number from 0 to 1 inclusive. |
| `marks` | No | Rings and strips placed on the photo. Defaults to an empty list. | At most 64 marks. |
| `marks[].shape` | Yes, in each mark | Shape of the mark. | Exactly `ring` or `strip`, in lowercase. |
| `marks[].at` | Yes, in each mark | Place of the mark as `[x, y]`. | Two finite numbers, each from 0 to 1 inclusive. They are fractions of the picture width and height. |
| `marks[].size` | Yes, in each mark | Width and height of the mark as fractions of the picture. | Two finite numbers, each greater than 0 and at most 1. |
| `marks[].turn` | No | Rotation of the mark in degrees. Defaults to 0. | A finite number from -360 to 360 inclusive. |
| `marks[].follows` | Yes, in each mark | Role the mark follows. | One of the role values above. |
| `marks[].leds` | No | Number of lights in the mark. | If present, an integer from 1 to 512. Without it, the whole mark has one colour. |
| `marks[].first` | No | Number of the first light in the mark. Defaults to 0. | An integer from 0 to 4095. It must be 0 when `leds` is absent. A nonzero value needs `leds`. |

## 3. Rules for pictures

Every picture named in `scene.json` must exist at its exact path. Every other plain file in the zip must also be a valid PNG or JPEG, even if no field names it. Remove unnamed pictures. A stray file is refused.

Accepted picture formats are PNG (`.png`) and JPEG (`.jpg` or `.jpeg`). The extension matching is case insensitive, but the bytes must match the extension. A PNG named `.jpg` is refused, and so is a JPEG named `.png`. GIF, WebP, BMP, SVG and every other format are refused because the reader accepts only PNG and JPEG.

Each picture must have a width and height from 1 to 4096 pixels. A zero side or a side over 4096 is refused. The file must be whole. A truncated or damaged PNG or JPEG is refused.

The reader checks picture headers only. It does not decode the pictures. It does not compare picture sizes with `size` in `scene.json` or with each other. It does not require masks to be grey or half size. It sets no limit on all pictures together once decoded, so the part that draws them must enforce its own memory limit.

### LED map rules

Only a drawn layer's `leds` path is an LED map. Its pixel values number the lights: the red value of a pixel is the number of its light, counted from 1. 0 means no single light, and such a pixel gets the part's average colour. Every decoder must produce the exact same numbers from it, so its format is strict:

- It must be a PNG. A path ending in `.jpg` or `.jpeg` is refused, because JPEG compression changes the numbers.
- Its PNG bit depth must be exactly 8.
- Its PNG colour type must be 0 (grey) or 2 (RGB).
- It must have no transparency. Palette and alpha colour types are refused, and so is the `tRNS` chunk.
- It must have none of these chunks anywhere in the file: `tRNS`, `acTL`, `gAMA`, `cHRM`, `iCCP`, `cICP`. They cover transparency, animation and colour correction that can change the values.

These are all refused for an LED map: a 1-bit, 4-bit or 16-bit PNG; a palette PNG; a grey plus alpha PNG; an RGBA PNG; an animated PNG with `acTL`; a PNG with any of the six chunks above; and any JPEG.

The reader does not limit the light numbers stored in the map. It does not compare the map size with the base or mask size. The drawing side must check both. These restrictions apply only to LED maps. A photo, base or mask may be an ordinary PNG with another bit depth or colour type, or a JPEG.

## 4. What makes the reader refuse a file, and how to fix it

The reader refuses the whole case and gives one sentence. A JSON error also gives a line and column. Use these steps to fix common refusals.

| Refusal | Fix |
|---|---|
| The case is over 30,000,000 bytes packed. | Remove pictures, make pictures smaller, or repack with deflate. |
| The listed unpacked sizes add up to over 150,000,000 bytes. | Remove pictures or make them smaller. |
| `scene.json` is over 262,144 bytes. | Shorten the JSON. |
| There are more than 40 files, or more than 80 files and folders together. | Remove extra files and folders. The 40 file limit includes `scene.json`. |
| The case has no `scene.json`. | Put `scene.json` at the zip root with that exact spelling and case. `Scene.json` is not accepted. |
| A file is not `scene.json` or a PNG or JPEG. | Remove extras such as `Thumbs.db`, `desktop.ini`, notes, other JSON files and programs. |
| A path has a bad name. | Rename it with ASCII letters, digits, spaces, dots, `-`, `_` and `/` between folder parts. Do not use backslashes, colons, a leading `/`, empty parts, `.` or `..`. Do not start a part with a space or end it with a space or dot. Do not use a Windows device name. Keep the whole path at 100 characters or less and at 4 slash separated parts or less. |
| Two paths match when case is ignored, or a file and a folder share a path. | Remove the duplicate. Use one spelling for each folder everywhere. |
| An entry is a link, junction or other non plain file. | Rebuild the zip from real files only. Do not include links. |
| The zip is unsupported or damaged. | Rebuild it as a normal single disk zip using store or deflate. Do not use a password, zip64, a multi disk zip, an archive comment, a second file name extra field, a Unix link extra field, shared bytes between entries, cut bytes or extra bytes at the end. The header before each file must agree with the central list. |
| A file's listed size differs from its real size, or its checksum fails. | Rebuild the zip from the original files. |
| The JSON cannot be read. | Save it as UTF-8 text containing one object. Fix the reported line and column. Remove duplicate fields and stay within 8 levels. |
| `schema` is missing, wrong or newer than 1. | Set `"schema": 1`. A file with a schema above 1 needs an app newer than this reader. |
| A field is missing, has the wrong type or breaks a limit. | Correct it using section 2. |
| A look is missing a choice, uses a value not in that choice, or repeats another look's values. | Give every look exactly one declared value for every choice, and make each look's combination unique. Remove duplicate values in a choice. |
| `scene.json` names a picture that is not in the case. | Add the file at the exact path and case, or fix the path in the JSON. |
| A picture is damaged, is not what its extension says, or has a side of 0 or over 4096. | Re-export it as a valid PNG or JPEG within the size limit and give it the matching extension. |
| An LED map is a JPEG, has the wrong bit depth or colour type, or has a refused chunk. | Export it as a plain PNG with bit depth 8, colour type 0 (grey) or 2 (RGB), no transparency, no animation and none of the six refused chunks. |

## 5. Before sharing

A photo file can hold hidden data about where it was taken and when. This can include a GPS location, a time, camera details and other metadata. A PNG can also carry text metadata. The reader does not remove any of it. Removing it is the job of the person or app that saves or shares the photo.

Before putting a photo in a case file:

- Remove hidden metadata with a photo editor or an export option that omits location and camera data.
- Check the exported copy with a metadata viewer if one is available.
- Rotate and crop the photo upright first. The reader does not apply a JPEG rotation mark, and removing metadata can remove that mark too.
- Use neutral names for files, the case `id`, `name`, `author` and labels. They can identify you or your home.
- Build a fresh zip after cleaning the pictures.

The planned app asks before sharing a photo. It shows a preview and the line "People will see this photo".

## 6. What is not there yet

No app opens these files today. `cs-scene-file` reads and checks them, and `cs-scene3d` draws a case or a photo with its lights. Both are finished as code, but the app doesn't use them yet. There is no open command, case picker, sharing screen or metadata cleaner.

The shared case list and its review process are also plans.
