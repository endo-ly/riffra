# Merges the staged Sonalloy notices with the repository-root notices into
# the single THIRD_PARTY_NOTICES.md shipped with the distribution.
# Inputs: SONALLOY_NOTICES, RIFFRA_NOTICES, OUTPUT (all paths).

file(READ "${SONALLOY_NOTICES}" sonalloyNotices)
file(READ "${RIFFRA_NOTICES}" riffraNotices)

file(WRITE "${OUTPUT}" "${sonalloyNotices}\n${riffraNotices}")
