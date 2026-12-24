# Maps each workspace member in a Cargo.lock to every package it can reach,
# including itself, as sorted [name, version, source, checksum] entries.
# Run with `jq -R -s -f`. Any unexpected syntax is an error, so the caller can
# fall back to validating everything.

def field($key):
  ([match("(?m)^" + $key + " = \"([^\"]*)\"$").captures[0].string] | first) // "";

def id: [.name, .version, .source, .checksum];

if test("(?m)^version = 4$") | not then error("unsupported lockfile version") else . end
| if [match("(?m)^\\[.*$"; "g").string] | all(. == "[[package]]") | not
  then error("unsupported lockfile section") else . end
| [split("[[package]]\n")[1:][]
   | { name: field("name"), version: field("version"),
       source: field("source"), checksum: field("checksum"),
       deps: [match("(?m)^ \"([^\"]+)\",$"; "g").captures[0].string | split(" ")] }]
| (group_by(.name) | map({ key: .[0].name, value: . }) | from_entries) as $by_name
| def resolve:
    . as $dep
    | [$by_name[$dep[0]][]?
       | select($dep[1] == null or .version == $dep[1])
       | select($dep[2] == null or (.source | startswith($dep[2][1:-1])))]
    | if length == 1 then .[0] else error("unresolved dependency: \($dep | join(" "))") end;
  def closure:
    { seen: {}, todo: [.] }
    | until(.todo == [];
        .todo[0] as $package
        | ($package | id | tostring) as $key
        | .todo |= .[1:]
        | if .seen[$key] then .
          else .seen[$key] = ($package | id) | .todo += [$package.deps[] | resolve]
          end)
    | [.seen[]] | sort;
  [.[] | select(.source == "") | { key: .name, value: closure }] | from_entries
