pub struct Section {
    pub slug: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub items: &'static [(&'static str, &'static str)],
}
pub const NAV: &[Section] = &[
    Section {
        slug: "installation",
        title: "Installation",
        about: "Start with the desktop app for your first agent reply. Find release instructions and setup guides for laptop development and shared servers.",
        items: &[
            ("guides/user/getting-started", "Getting started"),
            ("deployment", "Deployment overview"),
            ("deployment/laptop", "Laptop"),
            ("deployment/self-hosting", "Self-hosting"),
            ("deployment/shared-backend", "Shared backend"),
            ("deployment/releases", "Releases"),
        ],
    },
    Section {
        slug: "user-guide",
        title: "User Guide",
        about: "Day-to-day HyperIdle: the interface, the three views, your agents, team rhythms, and settings.",
        items: &[
            ("guides/user", "Overview"),
            ("guides/user/getting-started", "Getting started"),
            ("guides/user/the-interface", "The interface"),
            ("guides/user/conversations", "Conversations"),
            ("guides/user/work", "Work"),
            ("guides/user/knowledge", "Knowledge"),
            ("guides/user/agents", "People and agents"),
            ("guides/user/your-page", "Your page"),
            ("guides/user/running-your-team", "Running your team"),
        ],
    },
    Section {
        slug: "developer-guide",
        title: "Developer Guide",
        about: "Contributor walkthroughs: setup, commands, testing, linting, and the conventions the repo builds by.",
        items: &[
            ("guides/developer", "Overview"),
            ("guides/developer/getting-started", "Getting started"),
            ("guides/developer/commands", "Commands"),
            ("guides/developer/testing", "Testing"),
            ("guides/developer/mock-data-policy", "Mock data policy"),
            (
                "guides/developer/linting-and-formatting",
                "Linting & formatting",
            ),
        ],
    },
    Section {
        slug: "concepts",
        title: "Concepts",
        about: "The product story from the source docs — what HyperIdle is, how work flows, and how knowledge compounds.",
        items: &[
            ("product", "Overview"),
            ("product/what-is-hyperidle", "What is HyperIdle?"),
            ("product/how-work-flows", "How work flows"),
            ("product/how-knowledge-compounds", "How knowledge compounds"),
        ],
    },
];
