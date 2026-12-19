"GameInfo"
{
	game	"test"
	FileSystem
	{
		// Made-up wrapper. Only the SearchPaths block mirrors the real file.
		SearchPaths
		{
			// These are optional language paths. They must be mounted first.
			// *LANGUAGE* will be replaced with the actual language name.
			Game_UILanguage		citadel_*LANGUAGE*

			// These are optional low-violence paths.
			Game_LowViolence	citadel_lv

			Game				citadel
			Game				core
		}
	}
	MaterialSystem2
	{
		RenderModes
		{
			game	Default
		}
	}
}
