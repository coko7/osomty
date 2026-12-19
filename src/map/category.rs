//! Categories of places, with their symbol and colour.

use ratatui::style::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Food,
    Drink,
    Shop,
    Health,
    Money,
    Lodging,
    Transport,
    Culture,
    Education,
    Worship,
    Other,
}

impl Category {
    pub const ALL: [Category; 11] = [
        Category::Food,
        Category::Drink,
        Category::Shop,
        Category::Health,
        Category::Money,
        Category::Lodging,
        Category::Transport,
        Category::Culture,
        Category::Education,
        Category::Worship,
        Category::Other,
    ];

    /// Classify an OpenMapTiles `poi` feature from its `class`/`subclass`.
    pub fn of(class: &str, subclass: &str) -> Category {
        let pick = |c: &str| match c {
            "restaurant" | "fast_food" | "food_court" | "bakery" | "ice_cream" | "pastry"
            | "confectionery" => Some(Category::Food),
            "cafe" | "bar" | "pub" | "beer" | "biergarten" | "nightclub" | "wine" => {
                Some(Category::Drink)
            }
            "shop" | "grocery" | "supermarket" | "convenience" | "clothing_store" | "clothes"
            | "alcohol_shop" | "butcher" | "jewelry" | "furniture" | "hardware" | "florist"
            | "gift" | "mobile_phone" | "optician" | "shoe" | "shoes" | "sports" | "stationery"
            | "toy" | "toys" | "books" | "hairdresser" | "beauty" | "laundry" | "electronics"
            | "deli" | "greengrocer" | "cosmetics" | "department_store" | "mall"
            | "marketplace" | "music" | "art" | "chemist" | "kiosk" | "tobacco" | "newsagent"
            | "bicycle" | "car" | "car_repair" | "pet" | "computer" | "variety_store"
            | "boutique" | "perfumery" | "tea" | "coffee" | "cheese" => Some(Category::Shop),
            "hospital" | "pharmacy" | "dentist" | "doctors" | "doctor" | "clinic"
            | "veterinary" => Some(Category::Health),
            "bank" | "atm" | "bureau_de_change" | "money_transfer" => Some(Category::Money),
            "lodging" | "hotel" | "hostel" | "motel" | "guest_house" | "campsite" | "apartment" => {
                Some(Category::Lodging)
            }
            "bus" | "railway" | "subway" | "tram" | "tram_stop" | "ferry_terminal"
            | "aerialway" | "parking" | "fuel" | "bicycle_rental" | "car_rental"
            | "charging_station" | "taxi" | "station" | "bus_station" | "bicycle_parking" => {
                Some(Category::Transport)
            }
            "museum" | "attraction" | "theatre" | "cinema" | "art_gallery" | "gallery"
            | "castle" | "monument" | "zoo" | "stadium" | "viewpoint" | "arts_centre"
            | "memorial" | "artwork" | "aquarium" | "theme_park" => Some(Category::Culture),
            "school" | "college" | "university" | "kindergarten" | "library" => {
                Some(Category::Education)
            }
            "place_of_worship" | "religion" => Some(Category::Worship),
            _ => None,
        };
        // Subclass (raw OSM tag value) is more precise, e.g. class=shop subclass=bakery.
        pick(subclass)
            .or_else(|| pick(class))
            .unwrap_or(Category::Other)
    }

    pub fn symbol(self) -> char {
        match self {
            Category::Food => '◆',
            Category::Drink => '◆',
            Category::Shop => '■',
            Category::Health => '+',
            Category::Money => '$',
            Category::Lodging => '⌂',
            Category::Transport => '▪',
            Category::Culture => '★',
            Category::Education => '▲',
            Category::Worship => '†',
            Category::Other => '•',
        }
    }

    pub fn color(self) -> Color {
        match self {
            Category::Food => Color::Rgb(255, 110, 90),
            Category::Drink => Color::Rgb(240, 190, 60),
            Category::Shop => Color::Rgb(220, 120, 235),
            Category::Health => Color::Rgb(110, 220, 120),
            Category::Money => Color::Rgb(130, 200, 130),
            Category::Lodging => Color::Rgb(100, 190, 240),
            Category::Transport => Color::Rgb(120, 150, 255),
            Category::Culture => Color::Rgb(250, 230, 120),
            Category::Education => Color::Rgb(205, 165, 115),
            Category::Worship => Color::Rgb(200, 200, 220),
            Category::Other => Color::Rgb(165, 165, 165),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Category::Food => "food",
            Category::Drink => "drinks",
            Category::Shop => "shops",
            Category::Health => "health",
            Category::Money => "money",
            Category::Lodging => "lodging",
            Category::Transport => "transport",
            Category::Culture => "culture",
            Category::Education => "education",
            Category::Worship => "worship",
            Category::Other => "other",
        }
    }
}
