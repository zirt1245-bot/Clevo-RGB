use colored::Colorize;
use rand::seq::IndexedRandom;

struct Color {
    name: &'static str,
    rgb: (u8, u8, u8),
}

const ALL_COLORS: &[Color] = &[
    Color {
        name: "red",
        rgb: (255, 0, 0),
    },
    Color {
        name: "green",
        rgb: (0, 255, 0),
    },
    Color {
        name: "blue",
        rgb: (0, 0, 255),
    },
    Color {
        name: "white",
        rgb: (255, 255, 255),
    },
    Color {
        name: "yellow",
        rgb: (255, 255, 0),
    },
    Color {
        name: "cyan",
        rgb: (0, 255, 255),
    },
    Color {
        name: "magenta",
        rgb: (255, 0, 255),
    },
    Color {
        name: "orange",
        rgb: (255, 128, 0),
    },
    Color {
        name: "pink",
        rgb: (255, 0, 127),
    },
    Color {
        name: "turquoise",
        rgb: (0, 128, 128),
    },
    Color {
        name: "violet",
        rgb: (127, 0, 255),
    },
    Color {
        name: "lime",
        rgb: (127, 255, 0),
    },
    Color {
        name: "golden",
        rgb: (255, 180, 50),
    },
    Color {
        name: "gray",
        rgb: (100, 100, 100),
    },
    Color {
        name: "purple",
        rgb: (128, 0, 255),
    },
    Color {
        name: "brown",
        rgb: (165, 42, 42),
    },
    Color {
        name: "light_blue",
        rgb: (173, 216, 230),
    },
    Color {
        name: "lavender",
        rgb: (181, 126, 220),
    },
];

pub fn get_color_by_name(name: &str) -> Result<(u8, u8, u8), String> {
    let lower_name = name.to_lowercase();
    if lower_name == "random" {
        return Ok(random_color());
    }

    match ALL_COLORS.iter().find(|color| color.name == lower_name) {
        Some(found_color) => Ok(found_color.rgb),
        None => {
            show_available_colors();
            Err(format!("Unknown color: '{}'", name))
        }
    }
}

pub fn random_color() -> (u8, u8, u8) {
    let mut rng = rand::rng();
    let chosen_color = ALL_COLORS.choose(&mut rng).unwrap();
    chosen_color.rgb
}

pub fn show_available_colors() {
    println!("\n Available colors:");
    print!("   ");
    for (i, color) in ALL_COLORS.iter().enumerate() {
        let (r, g, b) = color.rgb;
        if i > 0 {
            print!(", ");
        }
        print!("{}", color.name.truecolor(r, g, b));
    }
    println!("\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_known_colors() {
        assert_eq!(get_color_by_name("red"), Ok((255, 0, 0)));
        assert_eq!(get_color_by_name("green"), Ok((0, 255, 0)));
        assert_eq!(get_color_by_name("blue"), Ok((0, 0, 255)));
        assert_eq!(get_color_by_name("white"), Ok((255, 255, 255)));
        assert_eq!(get_color_by_name("yellow"), Ok((255, 255, 0)));
        assert_eq!(get_color_by_name("cyan"), Ok((0, 255, 255)));
        assert_eq!(get_color_by_name("magenta"), Ok((255, 0, 255)));
        assert_eq!(get_color_by_name("orange"), Ok((255, 128, 0)));
        assert_eq!(get_color_by_name("pink"), Ok((255, 0, 127)));
        assert_eq!(get_color_by_name("turquoise"), Ok((0, 128, 128)));
        assert_eq!(get_color_by_name("violet"), Ok((127, 0, 255)));
        assert_eq!(get_color_by_name("lime"), Ok((127, 255, 0)));
        assert_eq!(get_color_by_name("golden"), Ok((255, 180, 50)));
        assert_eq!(get_color_by_name("purple"), Ok((128, 0, 255)));
        assert_eq!(get_color_by_name("brown"), Ok((165, 42, 42)));
        assert_eq!(get_color_by_name("light_blue"), Ok((173, 216, 230)));
        assert_eq!(get_color_by_name("gray"), Ok((100, 100, 100)));
        assert_eq!(get_color_by_name("lavender"), Ok((181, 126, 220)));
    }

    #[test]
    fn test_case_insensitive() {
        assert_eq!(get_color_by_name("RED"), Ok((255, 0, 0)));
        assert_eq!(get_color_by_name("Green"), Ok((0, 255, 0)));
        assert_eq!(get_color_by_name("BLUE"), Ok((0, 0, 255)));
        assert_eq!(get_color_by_name("White"), Ok((255, 255, 255)));
    }

    #[test]
    fn test_unknown_color_returns_error() {
        let result = get_color_by_name("nonexistent");
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.contains("nonexistent"));
    }

    #[test]
    fn test_empty_string_returns_error() {
        let result = get_color_by_name("");
        assert!(result.is_err());
    }

    #[test]
    fn test_random() {
        let result = get_color_by_name("random");
        assert!(result.is_ok());

        let rgb = result.unwrap();
        assert!(ALL_COLORS.iter().any(|color| color.rgb == rgb));

        let case_result = get_color_by_name("RANDOM");
        assert!(case_result.is_ok());
    }
}
