use crate::{CoreError, ModId, Profile};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ModuleKey(String);

impl ModuleKey {
    pub fn new(name: &str) -> Result<Self, CoreError> {
        let mut name = name.replace('\\', "/").to_lowercase();
        if name.ends_with(".lua") {
            name.truncate(name.len() - 4);
        }
        if name.is_empty() || name.contains('\0') {
            return Err(CoreError::new(
                "module",
                "Module name must be nonempty and contain no NUL",
            ));
        }
        Ok(Self(name))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn alias(&self) -> Option<Self> {
        self.0
            .split_once('/')
            .map(|(_, tail)| Self(tail.to_owned()))
    }
    pub fn shared(&self) -> bool {
        self.0.starts_with("shared/")
    }
}

impl TryFrom<String> for ModuleKey {
    type Error = CoreError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value)
    }
}
impl From<ModuleKey> for String {
    fn from(value: ModuleKey) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub filename: PathBuf,
    pub text: String,
}

/// The largest patch file a profile may name.
pub const PATCH_LIMIT: u64 = 256 * 1024;

/// Exact edits to one upstream source file, made in memory before it compiles.
/// The file on disk is never changed. Each `(find, replace)` edit must occur
/// exactly once, counting overlapping occurrences; if any edit does not, none
/// are made and the file runs as published. A matching anchor says nothing about
/// the code around it, so keep anchors specific.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Patch {
    /// Path below `media/lua`, as `exclude` names it, such as `client/Example/Tip.lua`.
    pub file: String,
    /// What the edits fix, for the journal.
    pub reason: String,
    pub edits: Vec<(String, String)>,
}

impl Patch {
    pub fn new(file: &str, reason: &str, edits: &[(&str, &str)]) -> Self {
        Self {
            file: file.to_owned(),
            reason: reason.to_owned(),
            edits: edits
                .iter()
                .map(|(find, replace)| ((*find).to_owned(), (*replace).to_owned()))
                .collect(),
        }
    }

    pub fn targets(&self, source: &Source) -> bool {
        source.name.eq_ignore_ascii_case(&self.file)
    }

    pub fn apply(&self, text: &str) -> Result<String, String> {
        // A file with Windows line endings gets multi-line edits with them too.
        let crlf = text.contains("\r\n");
        let lines = |value: &str| {
            if crlf && !value.contains('\r') {
                value.replace('\n', "\r\n")
            } else {
                value.to_owned()
            }
        };
        let mut found = Vec::with_capacity(self.edits.len());
        for (index, (find, replace)) in self.edits.iter().enumerate() {
            let find = lines(find);
            // Every start, overlapping ones included: "aba" occurs twice in "ababa".
            let at: Vec<usize> = if find.is_empty() {
                Vec::new()
            } else {
                text.char_indices()
                    .map(|(at, _)| at)
                    .filter(|&at| text[at..].starts_with(&find))
                    .take(2)
                    .collect()
            };
            if at.len() != 1 {
                return Err(format!(
                    "edit {} {} instead of once",
                    index + 1,
                    if at.is_empty() {
                        "matched nothing"
                    } else {
                        "matched more than once"
                    }
                ));
            }
            found.push((at[0], at[0] + find.len(), lines(replace), index));
        }
        found.sort_unstable();
        let mut result = String::with_capacity(text.len());
        let mut end = 0;
        for (start, stop, replace, index) in found {
            if start < end {
                return Err(format!("edit {} overlaps another edit", index + 1));
            }
            result.push_str(&text[end..start]);
            result.push_str(&replace);
            end = stop;
        }
        result.push_str(&text[end..]);
        Ok(result)
    }

    /// Reads a patch file's text. Outside a block, a line is blank, a `#`
    /// comment, `file: path` starting a patch, or `reason: text` for it. Each
    /// edit is a block of whole lines:
    ///
    /// ```text
    /// <<<<<<< find
    /// exact text to find
    /// =======
    /// its replacement
    /// >>>>>>> replace
    /// ```
    pub fn parse(text: &str) -> Result<Vec<Patch>, String> {
        enum Block {
            Outside,
            Find(usize, Vec<String>),
            Replace(usize, String, Vec<String>),
        }
        const FIND: &str = "<<<<<<< find";
        const SPLIT: &str = "=======";
        const REPLACE: &str = ">>>>>>> replace";
        let mut patches: Vec<Patch> = Vec::new();
        let mut block = Block::Outside;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            let line = line.strip_suffix('\r').unwrap_or(line);
            block = match block {
                Block::Outside => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        Block::Outside
                    } else if let Some(file) = trimmed.strip_prefix("file:") {
                        let file = file.trim().replace('\\', "/");
                        let lower = file.to_lowercase();
                        // Only these name a source LuaBuddy loads; anything else could never match.
                        if !(lower.starts_with("client/") || lower.starts_with("shared/"))
                            || !lower.ends_with(".lua")
                            || file
                                .split('/')
                                .any(|part| part.is_empty() || part == "." || part == "..")
                        {
                            return Err(format!(
                                "line {number}: file: needs a Lua file below media/lua starting client/ or shared/, such as client/Example/Tip.lua"
                            ));
                        }
                        if patches.last().is_some_and(|patch| patch.edits.is_empty()) {
                            return Err(format!(
                                "line {number}: the file: before this one has no edits"
                            ));
                        }
                        patches.push(Patch {
                            file,
                            reason: String::new(),
                            edits: Vec::new(),
                        });
                        Block::Outside
                    } else if let Some(reason) = trimmed.strip_prefix("reason:") {
                        let Some(patch) = patches.last_mut() else {
                            return Err(format!(
                                "line {number}: reason: comes after the file: it describes"
                            ));
                        };
                        patch.reason = reason.trim().to_owned();
                        Block::Outside
                    } else if line.trim_end() == FIND {
                        if patches.is_empty() {
                            return Err(format!(
                                "line {number}: an edit needs a file: line before it"
                            ));
                        }
                        Block::Find(number, Vec::new())
                    } else {
                        return Err(format!(
                            "line {number}: expected file:, reason:, a # comment or <<<<<<< find"
                        ));
                    }
                }
                Block::Find(start, mut lines) => {
                    // A marker out of place means a block is missing its end; text
                    // swallowed into an edit would otherwise be spliced into the mod.
                    if line.trim_end() == SPLIT {
                        Block::Replace(start, lines.join("\n"), Vec::new())
                    } else if line.trim_end() == FIND || line.trim_end() == REPLACE {
                        return Err(format!(
                            "line {number}: the edit starting on line {start} needs ======= before this marker"
                        ));
                    } else {
                        lines.push(line.to_owned());
                        Block::Find(start, lines)
                    }
                }
                Block::Replace(start, find, mut lines) => {
                    if line.trim_end() == FIND || line.trim_end() == SPLIT {
                        return Err(format!(
                            "line {number}: the edit starting on line {start} needs >>>>>>> replace before this marker"
                        ));
                    } else if line.trim_end() == REPLACE {
                        if find.is_empty() {
                            return Err(format!("line {start}: the text to find is empty"));
                        }
                        if let Some(patch) = patches.last_mut() {
                            patch.edits.push((find, lines.join("\n")));
                        }
                        Block::Outside
                    } else {
                        lines.push(line.to_owned());
                        Block::Replace(start, find, lines)
                    }
                }
            };
        }
        match block {
            Block::Outside => {}
            Block::Find(start, _) | Block::Replace(start, _, _) => {
                return Err(format!(
                    "line {start}: the edit starting here never ends with >>>>>>> replace"
                ));
            }
        }
        if patches.is_empty() {
            return Err("it has no file: line".into());
        }
        if patches.last().is_some_and(|patch| patch.edits.is_empty()) {
            return Err(format!("{} has no edits", patches[patches.len() - 1].file));
        }
        Ok(patches)
    }
}

/// The patch files that apply to a profile's mod: the one beside its hook's
/// template, `<hook>.patch` in `templates`, when it exists, then the files the
/// profile names itself.
pub fn patch_files(profile: &Profile, templates: Option<&Path>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let (Some(hook), Some(templates)) = (&profile.hook, templates) {
        let bundled = templates.join(format!("{hook}.patch"));
        if bundled.is_file() {
            files.push(bundled);
        }
    }
    files.extend(profile.patch.iter().cloned());
    files
}

/// Reads patch files, each a regular file of at most [`PATCH_LIMIT`] bytes,
/// pairing every patch with the file it came from. One unusable file is
/// reported without stopping the others.
pub fn read_patches(files: &[PathBuf]) -> (Vec<(PathBuf, Patch)>, Vec<CoreError>) {
    let mut patches = Vec::new();
    let mut errors = Vec::new();
    for path in files {
        let read = || -> Result<Vec<Patch>, String> {
            let limit = || "expected a regular patch file of at most 256 KiB".to_owned();
            // One handle, checked and then read with a bound, so the file can't
            // change between the check and the read.
            let file = fs::File::open(path).map_err(|e| e.to_string())?;
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() > PATCH_LIMIT {
                return Err(limit());
            }
            let mut bytes = Vec::new();
            file.take(PATCH_LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > PATCH_LIMIT {
                return Err(limit());
            }
            Patch::parse(
                &String::from_utf8(bytes)
                    .map_err(|_| "a patch file must be UTF-8 text".to_owned())?,
            )
        };
        match read() {
            Ok(found) => patches.extend(found.into_iter().map(|patch| (path.clone(), patch))),
            Err(message) => errors.push(CoreError::new("patch", message).at(path)),
        }
    }
    (patches, errors)
}

pub fn scan_sources(
    profile: &Profile,
    roots: &[PathBuf],
    active: &BTreeSet<ModId>,
) -> Result<Vec<Source>, CoreError> {
    let patterns = profile
        .exclusions(active)
        .iter()
        .map(|s| Glob::parse(s))
        .collect::<Result<Vec<_>, _>>()?;
    let mut sources = BTreeMap::new();
    for root in roots {
        for phase in ["shared", "client"] {
            let mut files = Vec::new();
            for directory in directories_named(root, &["media", "lua", phase])? {
                let first = files.len();
                source_files(&directory, &mut files)?;
                files[first..].sort();
            }
            for file in files {
                let relative = file
                    .components()
                    .skip(root.components().count() + 3)
                    .collect::<PathBuf>();
                let name = format!("{phase}/{}", relative.to_string_lossy().replace('\\', "/"));
                let lower = name.to_lowercase();
                if !lower.ends_with(".lua")
                    || lower.starts_with("shared/translate/")
                    || patterns.iter().any(|p| p.matches(&name))
                {
                    continue;
                }
                let text = fs::read_to_string(&file)
                    .map_err(|e| CoreError::new("source-read", e.to_string()).at(&file))?;
                let filename = absolute_normalized_path(&file)?;
                sources.insert(
                    lower,
                    Source {
                        name,
                        filename,
                        text,
                    },
                );
            }
        }
    }
    if sources.is_empty() {
        return Err(CoreError::new(
            "source-scan",
            format!("No client or shared Lua files for {}", profile.id),
        )
        .at(&profile.file));
    }
    Ok(sources.into_values().collect())
}

pub fn absolute_normalized_path(path: &Path) -> Result<PathBuf, CoreError> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|e| CoreError::new("path", e.to_string()))?
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

/// Directories below `root` whose path matches, ignoring case as the game does.
fn directories_named(root: &Path, segments: &[&str]) -> Result<Vec<PathBuf>, CoreError> {
    let mut candidates = vec![root.to_owned()];
    for segment in segments {
        let mut matching = Vec::new();
        for directory in candidates {
            if !directory.is_dir() {
                continue;
            }
            for entry in fs::read_dir(&directory)
                .map_err(|e| CoreError::new("source-scan", e.to_string()).at(&directory))?
            {
                let entry = entry
                    .map_err(|e| CoreError::new("source-scan", e.to_string()).at(&directory))?;
                if entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(segment)
                    && entry.path().is_dir()
                {
                    matching.push(entry.path());
                }
            }
        }
        matching.sort();
        candidates = matching;
    }
    Ok(candidates)
}

fn source_files(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), CoreError> {
    for entry in fs::read_dir(directory)
        .map_err(|e| CoreError::new("source-scan", e.to_string()).at(directory))?
    {
        let entry =
            entry.map_err(|e| CoreError::new("source-scan", e.to_string()).at(directory))?;
        let kind = entry
            .file_type()
            .map_err(|e| CoreError::new("source-scan", e.to_string()).at(entry.path()))?;
        if kind.is_dir() {
            source_files(&entry.path(), files)?;
        } else if kind.is_file() || kind.is_symlink() && entry.path().is_file() {
            files.push(entry.path());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Generation(pub u64);

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Owner {
    pub id: ModId,
    pub generation: Generation,
}

#[derive(Debug)]
pub enum ModuleState<T> {
    Prepared,
    Loading,
    Loaded(Option<T>),
    Failed(String),
}

#[derive(Debug)]
pub struct Module<T> {
    pub source: Source,
    pub owner: Owner,
    pub state: ModuleState<T>,
}

#[derive(Debug)]
pub enum Require<'a, T> {
    Delegate,
    Execute(ModuleKey),
    Cached(Option<&'a T>),
}

#[derive(Debug)]
pub struct ModuleRegistry<T> {
    modules: BTreeMap<ModuleKey, Module<T>>,
    shadowed: BTreeMap<(Owner, ModuleKey), Module<T>>,
    aliases: BTreeMap<ModuleKey, ModuleKey>,
}

impl<T> Default for ModuleRegistry<T> {
    fn default() -> Self {
        Self {
            modules: BTreeMap::new(),
            shadowed: BTreeMap::new(),
            aliases: BTreeMap::new(),
        }
    }
}

impl<T> ModuleRegistry<T> {
    pub fn get(&self, key: &ModuleKey) -> Option<&Module<T>> {
        self.modules.get(key)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&ModuleKey, &Module<T>)> {
        self.modules.iter()
    }
    pub fn provider(&self, name: &ModuleKey) -> Option<&ModuleKey> {
        self.aliases.get(name)
    }

    pub fn register(&mut self, owner: Owner, sources: Vec<Source>) -> Result<(), CoreError> {
        let entries = sources
            .into_iter()
            .map(|source| ModuleKey::new(&source.name).map(|key| (key, source)))
            .collect::<Result<Vec<_>, _>>()?;
        for (key, source) in entries {
            if let Some(previous) = self.modules.insert(
                key.clone(),
                Module {
                    source,
                    owner: owner.clone(),
                    state: ModuleState::Prepared,
                },
            ) {
                self.shadowed
                    .insert((previous.owner.clone(), key), previous);
            }
        }
        self.rebuild_aliases();
        Ok(())
    }

    pub fn require(&self, name: &str) -> Result<Require<'_, T>, CoreError> {
        let name = ModuleKey::new(name)?;
        let Some(key) = self.aliases.get(&name) else {
            return Ok(Require::Delegate);
        };
        let Some(module) = self.modules.get(key) else {
            return Err(CoreError::new("module", "Alias has no registered source"));
        };
        match &module.state {
            ModuleState::Prepared => Ok(Require::Execute(key.clone())),
            ModuleState::Loading => Err(CoreError::new(
                "require",
                format!("Circular Lua dependency: {}", key.as_str()),
            )),
            ModuleState::Loaded(value) => Ok(Require::Cached(value.as_ref())),
            ModuleState::Failed(message) => Err(CoreError::new("require", message)),
        }
    }

    pub fn begin(&mut self, key: &ModuleKey) -> Result<(), CoreError> {
        let owner = self
            .modules
            .get(key)
            .ok_or_else(|| CoreError::new("require", "Unknown source"))?
            .owner
            .clone();
        self.begin_owned(&owner, key)
    }

    pub fn owned(&self, owner: &Owner, key: &ModuleKey) -> Option<&Module<T>> {
        self.modules
            .get(key)
            .filter(|module| &module.owner == owner)
            .or_else(|| self.shadowed.get(&(owner.clone(), key.clone())))
    }

    pub fn require_owned(
        &self,
        owner: &Owner,
        key: &ModuleKey,
    ) -> Result<Require<'_, T>, CoreError> {
        let module = self
            .owned(owner, key)
            .ok_or_else(|| CoreError::new("require", "Unknown owned source"))?;
        match &module.state {
            ModuleState::Prepared => Ok(Require::Execute(key.clone())),
            ModuleState::Loading => Err(CoreError::new(
                "require",
                format!("Circular Lua dependency: {}", key.as_str()),
            )),
            ModuleState::Loaded(value) => Ok(Require::Cached(value.as_ref())),
            ModuleState::Failed(message) => Err(CoreError::new("require", message)),
        }
    }

    fn owned_mut(&mut self, owner: &Owner, key: &ModuleKey) -> Option<&mut Module<T>> {
        if self
            .modules
            .get(key)
            .is_some_and(|module| &module.owner == owner)
        {
            self.modules.get_mut(key)
        } else {
            self.shadowed.get_mut(&(owner.clone(), key.clone()))
        }
    }

    pub fn begin_owned(&mut self, owner: &Owner, key: &ModuleKey) -> Result<(), CoreError> {
        let module = self
            .owned_mut(owner, key)
            .ok_or_else(|| CoreError::new("require", "Unknown source"))?;
        if !matches!(module.state, ModuleState::Prepared) {
            return Err(CoreError::new(
                "require",
                "Source is already executing, loaded, or failed",
            ));
        }
        module.state = ModuleState::Loading;
        Ok(())
    }

    pub fn finish(
        &mut self,
        key: &ModuleKey,
        value: Result<Option<T>, String>,
    ) -> Result<(), CoreError> {
        let owner = self
            .modules
            .get(key)
            .ok_or_else(|| CoreError::new("require", "Unknown source"))?
            .owner
            .clone();
        self.finish_owned(&owner, key, value)
    }

    pub fn finish_owned(
        &mut self,
        owner: &Owner,
        key: &ModuleKey,
        value: Result<Option<T>, String>,
    ) -> Result<(), CoreError> {
        let module = self
            .owned_mut(owner, key)
            .ok_or_else(|| CoreError::new("require", "Unknown source"))?;
        if !matches!(module.state, ModuleState::Loading) {
            return Err(CoreError::new(
                "require",
                "Only an executing source can finish",
            ));
        }
        module.state = match value {
            Ok(value) => ModuleState::Loaded(value),
            Err(message) => ModuleState::Failed(message),
        };
        Ok(())
    }

    pub fn fail_owner(&mut self, owner: &Owner, error: &str) {
        for module in self
            .modules
            .values_mut()
            .chain(self.shadowed.values_mut())
            .filter(|module| &module.owner == owner)
        {
            module.state = ModuleState::Failed(format!("Mod unavailable: {}: {error}", owner.id));
        }
    }

    pub fn remove_owner(&mut self, owner: &Owner) {
        let removed: Vec<_> = self
            .modules
            .iter()
            .filter(|(_, module)| &module.owner == owner)
            .map(|(key, _)| key.clone())
            .collect();
        self.modules.retain(|_, module| &module.owner != owner);
        self.shadowed.retain(|(previous, _), _| previous != owner);
        for key in removed {
            let replacement = self
                .shadowed
                .keys()
                .filter(|(_, previous)| previous == &key)
                .max_by_key(|(owner, _)| owner.generation)
                .cloned();
            if let Some(replacement) = replacement
                && let Some(module) = self.shadowed.remove(&replacement)
            {
                self.modules.insert(key, module);
            }
        }
        self.rebuild_aliases();
    }

    fn rebuild_aliases(&mut self) {
        self.aliases.clear();
        for key in self.modules.keys() {
            self.aliases.insert(key.clone(), key.clone());
        }
        for key in self.modules.keys() {
            if let Some(alias) = key.alias() {
                let previous = self.aliases.get(&alias);
                if previous.is_none_or(|previous| key.shared() || !previous.shared()) {
                    self.aliases.insert(alias, key.clone());
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Token {
    Literal(char),
    Star,
    Recursive,
    Any,
    Class {
        inverted: bool,
        ranges: Vec<(char, char)>,
    },
}

#[derive(Debug, Clone)]
pub struct Glob(Vec<Vec<Token>>);

impl Glob {
    pub fn parse(pattern: &str) -> Result<Self, CoreError> {
        let alternatives = expand_braces(pattern)?;
        alternatives
            .into_iter()
            .map(|pattern| {
                let mut chars = pattern.chars().peekable();
                let mut tokens = Vec::new();
                while let Some(ch) = chars.next() {
                    tokens.push(match ch {
                        '*' if chars.peek() == Some(&'*') => {
                            chars.next();
                            Token::Recursive
                        }
                        '*' => Token::Star,
                        '?' => Token::Any,
                        '\\' => Token::Literal(
                            chars
                                .next()
                                .ok_or_else(|| CoreError::new("exclude", "Trailing glob escape"))?,
                        ),
                        '[' => {
                            let inverted = chars.peek() == Some(&'!');
                            if inverted {
                                chars.next();
                            }
                            let mut members = Vec::new();
                            loop {
                                let first = chars.next().ok_or_else(|| {
                                    CoreError::new("exclude", "Unclosed glob character class")
                                })?;
                                if first == ']' && !members.is_empty() {
                                    break;
                                }
                                if chars.peek() == Some(&'-') {
                                    chars.next();
                                    let last = chars.next().ok_or_else(|| {
                                        CoreError::new("exclude", "Unclosed glob range")
                                    })?;
                                    if last == ']' || first > last {
                                        return Err(CoreError::new(
                                            "exclude",
                                            "Invalid glob character range",
                                        ));
                                    }
                                    members.push((first, last));
                                } else {
                                    members.push((first, first));
                                }
                            }
                            Token::Class {
                                inverted,
                                ranges: members,
                            }
                        }
                        other => Token::Literal(other),
                    });
                }
                Ok(tokens)
            })
            .collect::<Result<Vec<_>, CoreError>>()
            .map(Self)
    }

    pub fn matches(&self, value: &str) -> bool {
        let value: Vec<_> = value.chars().collect();
        self.0.iter().any(|tokens| {
            let mut row = vec![false; value.len() + 1];
            row[0] = true;
            for token in tokens {
                let mut next = vec![false; row.len()];
                for i in 0..row.len() {
                    match token {
                        Token::Star | Token::Recursive => {
                            next[i] = row[i]
                                || (i > 0
                                    && next[i - 1]
                                    && (matches!(token, Token::Recursive) || value[i - 1] != '/'));
                        }
                        _ if i > 0 && row[i - 1] => {
                            next[i] = match token {
                                Token::Literal(ch) => value[i - 1] == *ch,
                                Token::Any => value[i - 1] != '/',
                                Token::Class { inverted, ranges } => {
                                    value[i - 1] != '/'
                                        && (ranges
                                            .iter()
                                            .any(|(a, b)| *a <= value[i - 1] && value[i - 1] <= *b)
                                            != *inverted)
                                }
                                _ => false,
                            }
                        }
                        _ => {}
                    }
                }
                row = next;
            }
            row[value.len()]
        })
    }
}

fn expand_braces(pattern: &str) -> Result<Vec<String>, CoreError> {
    let mut escaped = false;
    let mut start = None;
    for (i, ch) in pattern.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '{' {
            if start.is_some() {
                return Err(CoreError::new(
                    "exclude",
                    "Nested glob groups are unsupported by the Java glob contract",
                ));
            }
            start = Some(i);
        } else if ch == '}' {
            let Some(start) = start else {
                return Err(CoreError::new("exclude", "Unmatched glob group delimiter"));
            };
            let mut result = Vec::new();
            for alternative in pattern[start + 1..i].split(',') {
                let expanded = format!("{}{alternative}{}", &pattern[..start], &pattern[i + 1..]);
                result.extend(expand_braces(&expanded)?);
                if result.len() > 1024 {
                    return Err(CoreError::new(
                        "exclude",
                        "Glob groups expand to more than 1024 alternatives",
                    ));
                }
            }
            return Ok(result);
        }
    }
    if start.is_some() {
        return Err(CoreError::new("exclude", "Unclosed glob group"));
    }
    Ok(vec![pattern.to_owned()])
}
