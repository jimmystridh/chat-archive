//! Groups Conversations into Themes by meaning: spherical k-means over each
//! Conversation's mean Passage vector. Deterministic, so the same Archive
//! gives the same Themes.

use crate::meta::Source;

use super::embedder::normalize;

const MAX_ROUNDS: usize = 40;
const SEED: u64 = 0x5eed_c4a7_a2c1_17e5;

/// Where one Conversation sits in meaning.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationVector {
    pub source: Source,
    pub id: String,
    /// Unit length.
    pub vector: Vec<f32>,
}

/// Conversations close in meaning, closest to the Theme's centre first.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Member {
    /// Position in the vectors given to [`themes`].
    pub index: usize,
    /// Cosine similarity to the Theme's centre, from -1 to 1.
    pub closeness: f32,
}

/// A count of Themes that reads well for `conversations` of them: about one
/// per hundred, at least two and at most sixty.
pub fn suggested_count(conversations: usize) -> usize {
    ((conversations as f64 / 4.0).sqrt().round() as usize).clamp(2, 60)
}

/// Splits `vectors` into at most `count` Themes, largest first.
pub fn themes(vectors: &[ConversationVector], count: usize) -> Vec<Theme> {
    let count = count.min(vectors.len());
    if count == 0 {
        return Vec::new();
    }
    let mut centres = first_centres(vectors, count);
    let mut assigned = vec![usize::MAX; vectors.len()];
    for _ in 0..MAX_ROUNDS {
        let mut changed = false;
        for (at, item) in vectors.iter().enumerate() {
            let (best, _) = closest(&item.vector, &centres);
            if assigned[at] != best {
                assigned[at] = best;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        centres = recentre(vectors, &assigned, &centres);
    }

    let mut grouped: Vec<Vec<Member>> = vec![Vec::new(); centres.len()];
    for (index, item) in vectors.iter().enumerate() {
        let centre = assigned[index];
        grouped[centre].push(Member {
            index,
            closeness: dot(&item.vector, &centres[centre]),
        });
    }
    let mut themes: Vec<Theme> = grouped
        .into_iter()
        .filter(|members| !members.is_empty())
        .map(|mut members| {
            members.sort_by(|a, b| b.closeness.total_cmp(&a.closeness));
            Theme { members }
        })
        .collect();
    themes.sort_by(|a, b| {
        b.members
            .len()
            .cmp(&a.members.len())
            .then(a.members[0].index.cmp(&b.members[0].index))
    });
    themes
}

/// k-means++: each next centre is drawn with odds growing with its distance
/// from the centres so far, from a fixed seed.
fn first_centres(vectors: &[ConversationVector], count: usize) -> Vec<Vec<f32>> {
    let mut random = SplitMix(SEED);
    let mut centres = vec![vectors[random.below(vectors.len())].vector.clone()];
    let mut distance: Vec<f32> = vectors
        .iter()
        .map(|item| 1.0 - dot(&item.vector, &centres[0]))
        .collect();
    while centres.len() < count {
        let total: f64 = distance.iter().map(|d| d.max(0.0) as f64).sum();
        let pick = if total <= 0.0 {
            random.below(vectors.len())
        } else {
            let mut target = random.unit() * total;
            distance
                .iter()
                .position(|d| {
                    target -= d.max(0.0) as f64;
                    target <= 0.0
                })
                .unwrap_or(vectors.len() - 1)
        };
        let centre = vectors[pick].vector.clone();
        for (item, d) in vectors.iter().zip(distance.iter_mut()) {
            *d = d.min(1.0 - dot(&item.vector, &centre));
        }
        centres.push(centre);
    }
    centres
}

/// Moves each centre to the mean of its members; an emptied centre takes
/// the Conversation that fits its own centre worst.
fn recentre(
    vectors: &[ConversationVector],
    assigned: &[usize],
    centres: &[Vec<f32>],
) -> Vec<Vec<f32>> {
    let dimensions = centres[0].len();
    let mut sums = vec![vec![0.0f32; dimensions]; centres.len()];
    let mut sizes = vec![0usize; centres.len()];
    for (item, &centre) in vectors.iter().zip(assigned) {
        sizes[centre] += 1;
        for (sum, value) in sums[centre].iter_mut().zip(&item.vector) {
            *sum += value;
        }
    }
    let worst_fit = || {
        (0..vectors.len())
            .min_by(|&a, &b| {
                let fit = |at: usize| dot(&vectors[at].vector, &centres[assigned[at]]);
                fit(a).total_cmp(&fit(b))
            })
            .unwrap_or(0)
    };
    sums.into_iter()
        .zip(sizes)
        .map(|(sum, size)| {
            if size == 0 {
                vectors[worst_fit()].vector.clone()
            } else {
                normalize(sum)
            }
        })
        .collect()
}

fn closest(vector: &[f32], centres: &[Vec<f32>]) -> (usize, f32) {
    centres
        .iter()
        .enumerate()
        .map(|(at, centre)| (at, dot(vector, centre)))
        .fold(
            (0, f32::MIN),
            |best, next| if next.1 > best.1 { next } else { best },
        )
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A small, seedable random number generator, so Themes are repeatable.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: &str, vector: [f32; 3]) -> ConversationVector {
        ConversationVector {
            source: Source::Claude,
            id: id.to_string(),
            vector: normalize(vector.to_vec()),
        }
    }

    fn ids(vectors: &[ConversationVector], theme: &Theme) -> Vec<String> {
        let mut ids: Vec<String> = theme
            .members
            .iter()
            .map(|m| vectors[m.index].id.clone())
            .collect();
        ids.sort();
        ids
    }

    #[test]
    fn separates_conversations_that_point_different_ways() {
        let vectors = vec![
            at("ferry-1", [1.0, 0.1, 0.0]),
            at("baking-1", [0.0, 1.0, 0.1]),
            at("ferry-2", [0.9, 0.0, 0.1]),
            at("baking-2", [0.1, 0.9, 0.0]),
            at("ferry-3", [1.0, 0.0, 0.0]),
        ];

        let found = themes(&vectors, 2);

        assert_eq!(found.len(), 2);
        assert_eq!(ids(&vectors, &found[0]), ["ferry-1", "ferry-2", "ferry-3"]);
        assert_eq!(ids(&vectors, &found[1]), ["baking-1", "baking-2"]);
        let closeness: Vec<f32> = found[0].members.iter().map(|m| m.closeness).collect();
        assert!(closeness.windows(2).all(|w| w[0] >= w[1]), "closest first");
    }

    #[test]
    fn is_repeatable_and_never_asks_for_more_themes_than_conversations() {
        let vectors = vec![at("a", [1.0, 0.0, 0.0]), at("b", [0.0, 1.0, 0.0])];

        assert_eq!(themes(&vectors, 5), themes(&vectors, 5));
        assert_eq!(themes(&vectors, 5).len(), 2);
        assert!(themes(&[], 3).is_empty());
    }

    #[test]
    fn suggests_about_one_theme_per_hundred_conversations_within_bounds() {
        assert_eq!(suggested_count(3), 2);
        assert_eq!(suggested_count(10_000), 50);
        assert_eq!(suggested_count(1_000_000), 60);
    }
}
