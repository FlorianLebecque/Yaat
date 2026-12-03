#!/usr/bin/env bash
# Scroll's plan lives in Gitea, its lasting knowledge in Stele.
#   milestone          = a phase (Daily driver, Extensibility, ...), its goal as description
#   issue [feature]    = one feature; its checklist items are its commits
#   issue [fork]       = an open question that blocks a feature
# Work that belongs to no phase is an issue with no milestone (`add -`):
#   issue [bug]        = something behaves wrongly
#   issue [debt]       = it works, but duplication or a missing check was left behind
#
# Speaks the Gitea API directly; needs only curl + jq.
set -euo pipefail

CFG=~/.config/tea/config.yml
TOKEN=$(sed -n 's/^ *token: *//p' "$CFG" | head -1)
BASE=$(sed -n 's|^ *url: *||p' "$CFG" | head -1)/api/v1
SLUG=$(git remote get-url "$(git remote | head -1)" | sed -E 's|\.git$||; s|.*[/:]([^/:]+/[^/]+)$|\1|')
R="$BASE/repos/$SLUG"

api()  { curl -fsS -H "Authorization: token $TOKEN" -H 'Content-Type: application/json' "$@"; }
uri()  { jq -rn --arg s "$1" '$s|@uri'; }
msid() { [ "$1" = - ] && echo null || api "$R/milestones/$(uri "$1")" | jq -r '.id'; }
# Indigo for work to build, amber for a decision waited on,
# red for what is broken, muted violet for what was knowingly left behind.
lblcolor() {
  case "$1" in
    feature) echo '#4f6bed' ;; fork) echo '#e8a317' ;;
    bug)     echo '#d73a4a' ;; debt) echo '#7d6a9c' ;;
    *)       echo '#8a8a8a' ;;
  esac
}
# Issue creation takes label IDs, not names, so resolve and create-on-first-use.
lblid() {
  local id
  id=$(api "$R/labels?limit=100" | jq -r --arg n "$1" '.[]|select(.name==$n)|.id')
  [ -n "$id" ] || id=$(jq -n --arg n "$1" --arg c "$(lblcolor "$1")" '{name:$n,color:$c}' | api -X POST "$R/labels" -d @- | jq -r '.id')
  echo "$id"
}

case "${1:-}" in
  ls)     api "$R/milestones?state=all" | jq -r '.[] | "\(.state)\t\(.open_issues) open / \(.closed_issues) done\t\(.title)"' ;;
  new)    jq -Rs --arg t "$2" '{title:$t,description:.}' | api -X POST "$R/milestones" -d @- | jq -r '"created: \(.title)"' ;;
  get)    api "$R/milestones/$(uri "$2")" | jq -j '.description' ;;
  set)    jq -Rs '{description:.}' | api -X PATCH "$R/milestones/$(uri "$2")" -d @- >/dev/null ;;
  done)   api -X PATCH "$R/milestones/$(uri "$2")" -d '{"state":"closed"}' >/dev/null ;;

  issues) p=1  # Gitea caps a page at 50 whatever limit asks for; `-` lists issues with no milestone
          if [ "$2" = - ]; then filter='map(select(.milestone == null))'; q=''; else filter='.'; q="&milestones=$(uri "$2")"; fi
          while page=$(api "$R/issues?state=all&type=issues&limit=50&page=$p$q") &&
                [ "$(printf '%s' "$page" | jq length)" -gt 0 ]; do
            printf '%s' "$page" | jq -r "$filter"' | .[] |
              (.body // "" | [scan("(?m)^- \\[[ x]\\]")] | length) as $n |
              (.body // "" | [scan("(?m)^- \\[x\\]")] | length) as $d |
              "#\(.number)\t\(.state)\t[\(.labels|map(.name)|join(","))]\t\(if $n > 0 then "\($d)/\($n)\t" else "" end)\(.title)"'
            p=$((p + 1))
          done ;;
  add)    jq -Rs --arg t "$4" --argjson m "$(msid "$2")" --argjson l "$(lblid "$3")" \
            '{title:$t,body:.,milestone:$m,labels:[$l]}' | api -X POST "$R/issues" -d @- | jq -r '"#\(.number) \(.title)"' ;;
  label)  api -X POST "$R/issues/$2/labels" -d "{\"labels\":[$(lblid "$3")]}" >/dev/null ;;
  body)   api "$R/issues/$2" | jq -j '.body' ;;
  edit)   jq -Rs '{body:.}' | api -X PATCH "$R/issues/$2" -d @- >/dev/null ;;
  # Ticks the first open checklist item starting with the given text.
  tick)   body=$(api "$R/issues/$2" | jq -r --arg t "$3" '
            .body | split("\n") as $l |
            ([$l | to_entries[] | select(.value | startswith("- [ ] " + $t)) | .key] | first) as $i |
            if $i == null then error("no open item starting with: \($t)") else $l | .[$i] |= "- [x]" + .[5:] | join("\n") end')
          jq -n --arg b "$body" '{body:$b}' | api -X PATCH "$R/issues/$2" -d @- >/dev/null ;;
  comment) jq -Rs '{body:.}' | api -X POST "$R/issues/$2/comments" -d @- >/dev/null ;;
  # Closing a fork with its resolution on the way out is what makes the decision
  # recoverable when it is written into Stele; an empty stdin just closes.
  close)  [ -t 0 ] || { jq -Rs '{body:.}' | api -X POST "$R/issues/$2/comments" -d @- >/dev/null; }
          api -X PATCH "$R/issues/$2" -d '{"state":"closed"}' >/dev/null ;;

  *) sed -n '2,8p' "$0" | sed 's/^# \?//' >&2
     echo >&2 "usage: gitea.sh ls | new|get|set|done <milestone>"
     echo >&2 "       gitea.sh issues <milestone|-> | add <milestone|-> <feature|fork|bug|debt> <title> | label <#> <label>"
     echo >&2 "       gitea.sh body|edit|comment|close <#> | tick <#> <item text>"
     echo >&2 "       (new/set/add/edit/comment/close read the body from stdin)"; exit 1 ;;
esac
