"GameInfo"
{
	game	"test"
	FileSystem
	{
// Deadlock Mod Manager - Start

		SearchPaths
        {  
            Game_UILanguage     citadel_*LANGUAGE*
            Game_LowViolence    citadel_lv
            Game                citadel/dmm_localization_default
            Game                citadel/addons
            Mod                 citadel
            Write               citadel          
            Game                citadel
            Mod                 core
            Write               core
            Game                core        
        }
// Deadlock Mod Manager - End
	}
	MaterialSystem2
	{
		RenderModes
		{
			game	Default
		}
	}
}
