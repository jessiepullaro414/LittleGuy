//! Small pleasures: `/roll`, `/flip`, `/pick` and `/8ball`. Nothing here is
//! saved beyond the chat or sent anywhere.

/// SplitMix64, seeded from the clock: fine for a coin, not for a secret.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Dice(seed)
    }

    /// 0 to `n` - 1.
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n.max(1)
    }
}

/// `/roll`, `/roll 20`, `/roll d20`, `/roll 3d6+2`.
pub fn roll(arg: &str, dice: &mut Dice) -> Result<String, String> {
    let how = || "Try `/roll`, `/roll d20` or `/roll 3d6+2`.".to_string();
    let arg: String = arg
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<String>();
    let (body, plus) = match arg.find(['+', '-']) {
        Some(i) => (&arg[..i], arg[i..].parse::<i64>().map_err(|_| how())?),
        None => (arg.as_str(), 0),
    };
    let number = |s: &str| s.parse::<u64>().map_err(|_| how());
    let (n, sides) = match body.split_once('d') {
        _ if body.is_empty() => (1, 6),
        None => (1, number(body)?),
        Some(("", s)) => (1, number(s)?),
        Some((n, s)) => (number(n)?, number(s)?),
    };
    if !(1..=20).contains(&n) || !(2..=1000).contains(&sides) || !(-1000..=1000).contains(&plus) {
        return Err("Up to 20 dice, of 2 to 1000 sides.".into());
    }
    let rolls: Vec<u64> = (0..n).map(|_| dice.below(sides) + 1).collect();
    let total = rolls.iter().sum::<u64>() as i64 + plus;
    if n == 1 && plus == 0 {
        return Ok(format!("Rolled a d{sides}: **{total}**"));
    }
    let shown: Vec<String> = rolls.iter().map(u64::to_string).collect();
    let extra = match plus {
        0 => String::new(),
        p if p > 0 => format!(" + {p}"),
        p => format!(" - {}", -p),
    };
    Ok(format!(
        "Rolled {n}d{sides}: {}{extra} = **{total}**",
        shown.join(" + ")
    ))
}

/// `/flip`
pub fn flip(dice: &mut Dice) -> String {
    let side = ["Heads", "Tails"][dice.below(2) as usize];
    format!("**{side}!**")
}

/// `/pick a, b or c`: one of them.
pub fn pick(arg: &str, dice: &mut Dice) -> Result<String, String> {
    let commas = arg.replace(" or ", ",").replace('\n', ",");
    let mut options: Vec<&str> = commas
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if options.len() < 2 {
        options = arg.split_whitespace().collect();
    }
    if options.len() < 2 {
        return Err("Between what? Try `/pick pizza, tacos or sushi`.".into());
    }
    let one = options[dice.below(options.len() as u64) as usize];
    Ok(format!("**{}**", littleguy_work::fmt::md(one)))
}

/// `/8ball will it work?`
pub fn eight_ball(dice: &mut Dice) -> String {
    const SAYS: [&str; 14] = [
        "Yes, and bring snacks.",
        "All signs point to yes.",
        "Without a doubt.",
        "Looks good from down here.",
        "Yes, once the tests pass.",
        "Very likely.",
        "Ask me again after a nap.",
        "Hard to say. Turn it off and on again.",
        "I can't tell. My ball is upside down.",
        "Better not tell you now.",
        "Don't count on it.",
        "My sources say no.",
        "Not on a Friday.",
        "Very doubtful.",
    ];
    format!("*{}*", SAYS[dice.below(SAYS.len() as u64) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dice_land_in_range() {
        let mut d = Dice::new(1);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..200 {
            let r = roll("", &mut d).unwrap();
            let n: u64 = r
                .trim_start_matches("Rolled a d6: **")
                .trim_end_matches("**")
                .parse()
                .unwrap();
            assert!((1..=6).contains(&n), "{r}");
            seen.insert(n);
        }
        assert_eq!(seen.len(), 6);
        assert!(roll("3d6 + 2", &mut d).unwrap().contains(" + 2 = **"));
        assert!(roll("2d4-1", &mut d).unwrap().contains(" - 1 = **"));
        assert!(roll("d20", &mut d).unwrap().starts_with("Rolled a d20"));
        assert!(roll("100", &mut d).unwrap().starts_with("Rolled a d100"));
        for bad in [
            "0d6",
            "d1",
            "21d6",
            "cheese",
            "3d",
            "d",
            "2d6+x",
            "d1001",
            "1d6+99999",
            "1d6-9223372036854775808",
            "99999999999999999999d6",
        ] {
            assert!(roll(bad, &mut d).is_err(), "{bad}");
        }
    }

    #[test]
    fn picks_one_of_them() {
        let mut d = Dice::new(2);
        for _ in 0..20 {
            let p = pick("pizza, tacos or sushi", &mut d).unwrap();
            assert!(["**pizza**", "**tacos**", "**sushi**"].contains(&p.as_str()));
            let p = pick("red blue", &mut d).unwrap();
            assert!(["**red**", "**blue**"].contains(&p.as_str()));
        }
        assert!(pick("", &mut d).is_err());
        assert!(pick("pizza", &mut d).is_err());
        assert!(["**Heads!**", "**Tails!**"].contains(&flip(&mut d).as_str()));
        assert!(eight_ball(&mut d).len() > 5);
    }
}
