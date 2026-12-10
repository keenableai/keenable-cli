# S10: Migrate from another search API

- **Story:** A developer has a small app on another search API and moves it to Keenable with the migrate guide.
- **Starts with:** the docs-qa key, and a 30-line sample app written from the "before" code of one `/migrate/*` page.
- **Surfaces:** the SDK or REST the page uses.
- **Pages it should need:** one `migrate/*` page, plus whatever it links to.
- **Task:** "This app uses <other API>. Move it to Keenable with the docs' migration guide. Keep its output format."
- **Finish line:** The app runs on Keenable and prints output of the same shape. The diff matches the one the page shows.
- **Grading:** Every parameter in the page's mapping table exists on Keenable with the stated meaning. Rotate through the migrate pages, one per run.
- **Cleanup:** none.
